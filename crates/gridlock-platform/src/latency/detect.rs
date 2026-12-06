//! Network & Latency: connection detection and the switches the panel offers
//! (legacy `latency_detect` / `latency_apply`).
//!
//! Windows switches: Delivery Optimization caps (lever on two policy
//! DWORDs), Wi-Fi adapter power saving (power setting), the TCP download cap
//! (receive-window auto-tuning) — all through the snapshot engine, so Restore
//! Points put back the exact originals — and the per-app upload throttle (QoS
//! ActiveStore policies GridLock owns by name; gone at the next restart).
//!
//! Linux switches: Wi-Fi power saving off (`iw`) and an upload shaper (CAKE
//! on the route's interface with `tc`) — both runtime-only.

use super::*;
use crate::Platform;
use gridlock_core::lever::{Domain, Lever, parse_in_range};
use gridlock_core::target::{Target, Value as TValue};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo};

pub const DO_KEY: &str = "HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\DeliveryOptimization";
pub const DO_BG: &str = "DOMaxBackgroundDownloadBandwidth";
pub const DO_FG: &str = "DOMaxForegroundDownloadBandwidth";

/// Known bulk uploaders the QoS throttle covers (exe names, fixed list).
pub const QOS_APPS: &[&str] = &[
    "obs64.exe",
    "OneDrive.exe",
    "Dropbox.exe",
    "GoogleDriveFS.exe",
    "qbittorrent.exe",
    "uTorrent.exe",
    "BitTorrent.exe",
    "bztransmit64.exe",
];
pub const QOS_PREFIX: &str = "GridLock-Throttle-";
/// Smallest per-app throttle GridLock will set (8 kbit/s).
pub const QOS_MIN_BPS: u64 = 8_000;

/// Background-transfer apps worth knowing about while gaming (lower-case
/// process names; Windows exe names and their Linux counterparts).
const BULK_APPS: &[(&str, &str)] = &[
    ("steam.exe", "Steam"),
    ("epicgameslauncher.exe", "Epic Games Launcher"),
    ("battle.net.exe", "Battle.net"),
    ("eadesktop.exe", "EA app"),
    ("onedrive.exe", "OneDrive"),
    ("dropbox.exe", "Dropbox"),
    ("googledrivefs.exe", "Google Drive"),
    ("qbittorrent.exe", "qBittorrent"),
    ("utorrent.exe", "uTorrent"),
    ("bittorrent.exe", "BitTorrent"),
    ("obs64.exe", "OBS Studio"),
    ("bztransmit64.exe", "Backblaze"),
    ("steam", "Steam"),
    ("steamwebhelper", "Steam"),
    ("qbittorrent", "qBittorrent"),
    ("transmission-gtk", "Transmission"),
    ("transmission-qt", "Transmission"),
    ("transmission-daemon", "Transmission"),
    ("ktorrent", "KTorrent"),
    ("deluge", "Deluge"),
    ("obs", "OBS Studio"),
    ("dropbox", "Dropbox"),
    ("insync", "Insync"),
    ("syncthing", "Syncthing"),
    ("nextcloud", "Nextcloud"),
    ("heroic", "Heroic"),
    ("lutris", "Lutris"),
    ("packagekitd", "PackageKit updates"),
    ("unattended-upgr", "Unattended upgrades"),
];

/// Levels netsh accepts, lowercase.
pub const AUTOTUNE_LEVELS: &[&str] = &["disabled", "highlyrestricted", "restricted", "normal", "experimental"];
/// Levels that count as "capped" for the switch.
pub const AUTOTUNE_CAPPED: &[&str] = &["disabled", "highlyrestricted", "restricted"];

/// Map Windows' spelling ("HighlyRestricted", "Normal" …) to netsh's.
pub fn normalize_autotune(level: &str) -> Option<&'static str> {
    let l: String = level.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    AUTOTUNE_LEVELS.iter().copied().find(|x| *x == l)
}

/// KB/s cap for Delivery Optimization: 80% of the measured download speed.
/// None when that rounds below 1 KB/s (0 would mean "unlimited").
pub fn do_cap_kbps(down_mbps: f64) -> Option<u32> {
    if !down_mbps.is_finite() || down_mbps <= 0.0 {
        return None;
    }
    let k = (down_mbps.min(10_000.0) * 125.0 * 0.8).floor();
    (k >= 1.0).then_some(k as u32)
}

/// Per-app outbound throttle: ONE budget of 85% of the measured upload speed,
/// split evenly between the throttled apps. None below QOS_MIN_BPS.
pub fn qos_rate_bps(up_mbps: f64, apps: usize) -> Option<u64> {
    if !up_mbps.is_finite() || up_mbps <= 0.0 {
        return None;
    }
    let r = (up_mbps.min(10_000.0) * 0.85 * 1e6 / apps.max(1) as f64).floor();
    (r >= QOS_MIN_BPS as f64).then_some(r as u64)
}

/// CAKE shaper bandwidth: 90% of the measured upload, whole Mbit/s.
pub fn cake_mbit(up_mbps: f64) -> Option<u32> {
    if !up_mbps.is_finite() || up_mbps <= 0.0 {
        return None;
    }
    Some(((up_mbps.min(10_000.0) * 0.9).floor() as u32).max(1))
}

#[derive(serde::Deserialize, Debug, Clone, PartialEq)]
pub struct QosPolicy {
    pub name: String,
    pub app: String,
    pub bps: u64,
}

pub fn qos_policy_name(exe: &str) -> String {
    format!("{QOS_PREFIX}{}", exe.strip_suffix(".exe").unwrap_or(exe))
}

/// The read-back set must be EXACTLY one policy per expected app, with the
/// right name, app match condition and rate — nothing missing, nothing extra.
pub fn verify_qos(expected_apps: &[&str], rate: u64, got: &[QosPolicy]) -> Result<(), String> {
    if got.len() != expected_apps.len() {
        return Err(format!("expected {} policies, found {}", expected_apps.len(), got.len()));
    }
    for a in expected_apps {
        let name = qos_policy_name(a);
        let Some(p) = got.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) else {
            return Err(format!("{name} is missing"));
        };
        if !p.app.eq_ignore_ascii_case(a) {
            return Err(format!("{name} matches {} instead of {a}", p.app));
        }
        if p.bps != rate {
            return Err(format!("{name} is set to {} bit/s instead of {rate}", p.bps));
        }
    }
    Ok(())
}

/// The connected WLAN interface that carries the route, and whether some
/// OTHER WLAN interface is connected.
pub fn route_wifi(wlan: &[WlanIface], route: Option<&PathInfo>) -> (Option<WlanIface>, bool) {
    let connected: Vec<&WlanIface> = wlan.iter().filter(|w| w.connected).collect();
    let on_route = route.and_then(|r| {
        connected
            .iter()
            .find(|w| r.adapter_desc.as_deref() == Some(w.description.as_str()) || r.adapter.as_deref() == Some(w.name.as_str()))
            .map(|w| (*w).clone())
    });
    let other = connected.iter().any(|w| on_route.as_ref().is_none_or(|r| r.name != w.name));
    (on_route, other)
}

fn running_names() -> std::collections::HashSet<String> {
    let Ok(mut sys) = sysinfo::System::new() else { return Default::default() };
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys.processes().values().map(|p| p.name().to_string_lossy().to_ascii_lowercase()).collect()
}

fn bulk_running(names: &std::collections::HashSet<String>) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = BULK_APPS.iter().filter(|(exe, _)| names.contains(*exe)).map(|(_, label)| *label).collect();
    v.dedup();
    v
}

/// Bulk uploaders from QOS_APPS running right now.
pub fn qos_running() -> Vec<&'static str> {
    let names = running_names();
    QOS_APPS.iter().copied().filter(|a| names.contains(&a.to_ascii_lowercase())).collect()
}

// ── Detection ────────────────────────────────────────────────

/// Connection type, Wi-Fi link, background traffic and the current state of
/// every switch. Unknowns stay null — never guessed.
pub fn detect(p: &Platform) -> Value {
    if p.is_simulated() {
        return json!({ "ok": true, "simulated": true, "route": PathInfo { medium: Some("ethernet"), adapter: Some("eth0".into()), ..Default::default() },
            "gateway": "192.168.1.1", "bulk_apps": [], "qos_running": [] });
    }
    #[cfg(windows)]
    return win_detect();
    #[cfg(not(windows))]
    linux_detect()
}

#[cfg(windows)]
const DETECT_PS: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$r = Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1
$a = $null; if ($r) { $a = Get-NetAdapter -InterfaceIndex $r.InterfaceIndex }
$rx = $null; $tx = $null
if ($a) {
  $s1 = Get-NetAdapterStatistics -Name $a.Name; Start-Sleep -Milliseconds 1000; $s2 = Get-NetAdapterStatistics -Name $a.Name
  if ($s1 -and $s2) { $rx = [double]($s2.ReceivedBytes - $s1.ReceivedBytes) * 8; $tx = [double]($s2.SentBytes - $s1.SentBytes) * 8 }
}
$tcp = Get-NetTCPSetting -SettingName Internet
$do = $null
if (Get-Command Get-DeliveryOptimizationStatus -ErrorAction SilentlyContinue) {
  $do = @(Get-DeliveryOptimizationStatus | Where-Object { [string]$_.Status -match 'Download' }).Count
}
$qos = $null
try {
  $q = @(Get-NetQosPolicy -PolicyStore ActiveStore -ErrorAction Stop | Where-Object { $_.Name -like 'GridLock-Throttle-*' })
  $qos = [pscustomobject]@{ count = $q.Count; bps = if ($q.Count) { [double]$q[0].ThrottleRateAction } else { $null }; apps = @($q | ForEach-Object { [string]$_.AppPathNameMatchCondition }) }
} catch { }
[pscustomobject]@{
  adapter = if ($a) { [pscustomobject]@{ name = [string]$a.Name; desc = [string]$a.InterfaceDescription; media = [string]$a.MediaType; physical = [string]$a.PhysicalMediaType; ndis = [int]$a.NdisPhysicalMedium; link = [string]$a.LinkSpeed; driver = [string]$a.DriverVersionString; driver_date = [string]$a.DriverDate } } else { $null }
  rx_bps = $rx; tx_bps = $tx
  autotuning = if ($tcp) { [string]$tcp.AutoTuningLevelLocal } else { $null }
  autotuning_policy = if ($tcp) { [string]$tcp.AutoTuningLevelEffective -eq 'GroupPolicy' } else { $null }
  ecn = if ($tcp) { [string]$tcp.EcnCapability } else { $null }
  do_active = $do
  qos = $qos
} | ConvertTo-Json -Compress -Depth 4
"#;

#[cfg(windows)]
fn win_detect() -> Value {
    use crate::windows::compat;
    let (out, _, _) = compat::ps(DETECT_PS);
    let ps: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
    let wlan_raw = super::win::netsh_wlan();
    let wlan = wlan_raw.as_deref().map(parse_netsh_wlan).unwrap_or_default();
    // 24H2+: netsh wlan needs the Location permission and prints a notice instead.
    let wlan_blocked = wlan.is_empty() && wlan_raw.as_deref().is_some_and(|s| s.to_ascii_lowercase().contains("location"));
    let route = route_v4(Ipv4Addr::new(1, 1, 1, 1)).map(|(idx, _)| path_info(idx));
    let (wifi, other_wifi) = route_wifi(&wlan, route.as_ref());
    let reg_u32 = |name: &str| match compat::reg_read_raw(DO_KEY, name) {
        Some(compat::RegValue::Dword(v)) => Some(v),
        _ => None,
    };
    let scheme = compat::get_active_scheme().unwrap_or_default();
    let names = running_names();
    json!({
        "ok": true,
        "elevated": compat::is_elevated(),
        "route": route,
        "other_wifi_connected": other_wifi,
        "adapter": ps.get("adapter").cloned().unwrap_or(Value::Null),
        "gateway": default_gateway().map(|g| g.to_string()),
        "rx_bps": ps.get("rx_bps").cloned().unwrap_or(Value::Null),
        "tx_bps": ps.get("tx_bps").cloned().unwrap_or(Value::Null),
        "autotuning": ps.get("autotuning").cloned().unwrap_or(Value::Null),
        "autotuning_policy": ps.get("autotuning_policy").cloned().unwrap_or(Value::Null),
        "autotuning_capped": ps.get("autotuning").and_then(|v| v.as_str()).and_then(normalize_autotune).map(|l| AUTOTUNE_CAPPED.contains(&l)),
        "ecn": ps.get("ecn").cloned().unwrap_or(Value::Null),
        "do_active": ps.get("do_active").cloned().unwrap_or(Value::Null),
        "qos": ps.get("qos").cloned().unwrap_or(Value::Null),
        "wifi": wifi,
        "wifi_blocked_by_location": wlan_blocked,
        "wifi_power": {
            "ac": compat::read_index_in(&scheme, crate::winsim::WIFI_SUB, crate::winsim::WIFI_PS, true),
            "dc": compat::read_index_in(&scheme, crate::winsim::WIFI_SUB, crate::winsim::WIFI_PS, false),
        },
        "do_caps": { "background_kbps": reg_u32(DO_BG), "foreground_kbps": reg_u32(DO_FG) },
        "bulk_apps": bulk_running(&names),
        "qos_running": QOS_APPS.iter().copied().filter(|a| names.contains(&a.to_ascii_lowercase())).collect::<Vec<_>>(),
    })
}

#[cfg(not(windows))]
fn linux_detect() -> Value {
    let route = route_v4(Ipv4Addr::new(1, 1, 1, 1));
    let info = route.map(|(idx, _)| path_info(idx));
    let dev = info.as_ref().and_then(|i| i.adapter.clone());
    // Background traffic over one second, from the route's own counters.
    let (rx_bps, tx_bps) = match route.map(|(idx, _)| idx) {
        Some(idx) => {
            let a = if_octets(idx);
            std::thread::sleep(Duration::from_secs(1));
            match (a, if_octets(idx)) {
                (Some((r1, t1)), Some((r2, t2))) => (Some(r2.saturating_sub(r1) as f64 * 8.0), Some(t2.saturating_sub(t1) as f64 * 8.0)),
                _ => (None, None),
            }
        }
        None => (None, None),
    };
    let wifi = dev.as_deref().and_then(super::linux::wifi_link);
    let other_wifi = std::fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .any(|n| Some(&n) != dev.as_ref() && super::linux::wifi_link(&n).is_some());
    let io = crate::linux::io::LinuxIo::real();
    let read = |t: Target| io.read(&t).ok().flatten().and_then(|v| v.as_text().map(str::to_string));
    let power_save = dev.as_ref().filter(|_| wifi.is_some()).and_then(|d| read(Target::WifiPowerSave { iface: d.clone() }));
    let qdisc = dev.as_ref().and_then(|d| read(Target::Qdisc { iface: d.clone() }));
    let names = running_names();
    json!({
        "ok": true,
        "route": info,
        "other_wifi_connected": other_wifi,
        "adapter": dev.as_ref().map(|d| json!({ "name": d, "link": link_speed(&std::fs::read_to_string(format!("/sys/class/net/{d}/speed")).unwrap_or_default()) })),
        "gateway": route.and_then(|(_, hop)| hop).map(|g| g.to_string()),
        "rx_bps": rx_bps,
        "tx_bps": tx_bps,
        "wifi": wifi,
        "wifi_power_save": power_save,
        "qdisc": qdisc,
        "ecn": std::fs::read_to_string("/proc/sys/net/ipv4/tcp_ecn").ok().map(|s| s.trim().to_string()),
        "congestion_control": std::fs::read_to_string("/proc/sys/net/ipv4/tcp_congestion_control").ok().map(|s| s.trim().to_string()),
        "bulk_apps": bulk_running(&names),
        "qos_running": [],
    })
}

/// What GridLock can see and change, read before each game-path round so
/// rounds taken under different settings aren't compared blindly.
pub fn settings_snapshot() -> Value {
    #[cfg(windows)]
    {
        use crate::windows::compat;
        let scheme = compat::get_active_scheme().unwrap_or_default();
        let reg_u32 = |name: &str| match compat::reg_read_raw(DO_KEY, name) {
            Some(compat::RegValue::Dword(v)) => Some(v),
            _ => None,
        };
        let io = crate::windows::io::WinIo::real();
        json!({
            "autotuning": io.read(&Target::TcpAutotuning).ok().flatten().and_then(|v| v.as_text().map(str::to_string)),
            "do_background_kbps": reg_u32(DO_BG),
            "do_foreground_kbps": reg_u32(DO_FG),
            "qos_policies": read_qos().ok().map(|v| v.len()),
            "wifi_power_ac": compat::read_index_in(&scheme, crate::winsim::WIFI_SUB, crate::winsim::WIFI_PS, true),
            "wifi_power_dc": compat::read_index_in(&scheme, crate::winsim::WIFI_SUB, crate::winsim::WIFI_PS, false),
        })
    }
    #[cfg(not(windows))]
    {
        let dev = route_v4(Ipv4Addr::new(1, 1, 1, 1)).and_then(|(i, _)| super::linux::iface_name(i));
        let io = crate::linux::io::LinuxIo::real();
        let read = |t: Target| io.read(&t).ok().flatten().and_then(|v| v.as_text().map(str::to_string));
        json!({
            "interface": dev,
            "qdisc": dev.clone().and_then(|d| read(Target::Qdisc { iface: d })),
            "wifi_power_save": dev.filter(|d| std::path::Path::new(&format!("/sys/class/net/{d}/wireless")).exists()).and_then(|d| read(Target::WifiPowerSave { iface: d })),
        })
    }
}

// ── Switches as tweaks and levers ────────────────────────────

fn meta(id: &str, name: &str, desc: &str, persistence: Persistence) -> TweakMeta {
    TweakMeta::new(id, name, desc)
        .category(Category::Network)
        .tier(Tier::Advanced)
        .privilege(Privilege::Admin)
        .persistence(persistence)
        .place("latency", "apply")
}

/// Windows: Delivery Optimization download caps (KB/s from Mbit/s).
pub struct DoCap {
    meta: TweakMeta,
}

impl Lever for DoCap {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, _io: &dyn SystemIo) -> Result<Domain, Refusal> {
        Ok(Domain::Range { min: 1, max: 10_000, step: 1, unit: "Mbit/s".into(), current: None, default: None })
    }
    fn desired_for(&self, _io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<TValue>)>, Refusal> {
        let mbps = parse_in_range(arg, 1, 10_000, "Mbit/s")?;
        let kbps = do_cap_kbps(mbps as f64).ok_or_else(|| Refusal::NotAllowed("speed too low to cap".into()))?;
        Ok([DO_BG, DO_FG].iter().map(|n| (Target::Registry { key: DO_KEY.into(), name: (*n).into() }, Some(TValue::U32(kbps)))).collect())
    }
}

/// Windows: Wi-Fi adapter power saving → Maximum Performance (AC and DC).
pub struct WinWifiPower {
    meta: TweakMeta,
}

impl Tweak for WinWifiPower {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<TValue>)>, Refusal> {
        let t = |ac| Target::WindowsPowerSetting { subgroup: crate::winsim::WIFI_SUB.into(), setting: crate::winsim::WIFI_PS.into(), ac };
        io.read(&t(true))
            .map_err(Refusal::Unsupported)?
            .ok_or_else(|| Refusal::Unsupported("this power plan has no Wi-Fi power setting".into()))?;
        Ok(vec![(t(true), Some(TValue::U32(0))), (t(false), Some(TValue::U32(0)))])
    }
}

/// Windows: the TCP download cap (receive-window auto-tuning disabled).
pub struct AutotuneCap {
    meta: TweakMeta,
}

impl Tweak for AutotuneCap {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<TValue>)>, Refusal> {
        io.read(&Target::TcpAutotuning).map_err(Refusal::Unsupported)?;
        Ok(vec![(Target::TcpAutotuning, Some(TValue::text("disabled")))])
    }
}

/// Tweaks and levers this module adds to the catalog.
pub type Catalog = (Vec<Box<dyn Tweak>>, Vec<Box<dyn Lever>>);

pub fn win_catalog() -> Catalog {
    let p = Persistence::Persistent;
    (
        vec![
            Box::new(WinWifiPower {
                meta: meta(
                    "win.latency.wifi-power",
                    "Wi-Fi power saving: off",
                    "Sets the Wi-Fi adapter's power saving mode to Maximum Performance (plugged in and on battery) in the active power plan, so the radio doesn't doze between packets. Costs battery on laptops.",
                    p,
                ),
            }),
            Box::new(AutotuneCap {
                meta: meta(
                    "win.latency.autotune-cap",
                    "TCP download cap",
                    "netsh autotuninglevel=disabled: pins each TCP connection's receive window at about 64 KB, so one big download (a launcher patching, Windows Update) can't fill the router queue your game shares. It does NOT lower ping by itself, and slows downloads on this PC. GridLock saves the current level and puts exactly that back.",
                    p,
                ),
            }),
        ],
        vec![Box::new(DoCap {
            meta: meta(
                "win.latency.do-cap",
                "Cap Windows Update downloads",
                "Delivery Optimization background and foreground download limits (Group Policy values), set to 80% of the measured download speed, so updates can't saturate the line while you play.",
                p,
            ),
        })],
    )
}

#[cfg(not(windows))]
/// Linux: Wi-Fi power saving off on the route's wireless interface.
pub struct LinuxWifiPower {
    meta: TweakMeta,
    iface: String,
}

#[cfg(not(windows))]
impl Tweak for LinuxWifiPower {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<TValue>)>, Refusal> {
        let t = Target::WifiPowerSave { iface: self.iface.clone() };
        io.read(&t)
            .map_err(Refusal::Unsupported)?
            .ok_or_else(|| Refusal::Unsupported("the driver doesn't report Wi-Fi power saving".into()))?;
        Ok(vec![(t, Some(TValue::text("off")))])
    }
}

#[cfg(not(windows))]
/// Linux: CAKE upload shaper on the route's interface (Mbit/s).
pub struct Cake {
    meta: TweakMeta,
    iface: String,
}

#[cfg(not(windows))]
impl Lever for Cake {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let cur = io.read(&Target::Qdisc { iface: self.iface.clone() }).map_err(Refusal::Unsupported)?;
        let cur = cur.as_ref().and_then(|v| v.as_text()).unwrap_or_default().to_string();
        if !crate::linux::allow::qdisc_value_allowed(&cur) {
            return Err(Refusal::Conflict(format!("{} already has a custom queue ({cur}); GridLock leaves it alone", self.iface)));
        }
        let current = cur.strip_prefix("cake:").and_then(|n| n.parse().ok());
        Ok(Domain::Range { min: 1, max: 10_000, step: 1, unit: "Mbit/s".into(), current, default: None })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<TValue>)>, Refusal> {
        self.domain(io)?;
        let mbit = parse_in_range(arg, 1, 10_000, "Mbit/s")?;
        Ok(vec![(Target::Qdisc { iface: self.iface.clone() }, Some(TValue::text(format!("cake:{mbit}"))))])
    }
}

/// The route's interface (`ip route get 1.1.1.1`), when it's a real one.
#[cfg(not(windows))]
fn route_iface(p: &Platform) -> Option<String> {
    if p.is_simulated() {
        return Some("eth0".into());
    }
    let (idx, _) = route_v4(Ipv4Addr::new(1, 1, 1, 1))?;
    super::linux::iface_name(idx).filter(|d| crate::linux::allow::valid_iface(d))
}

#[cfg(not(windows))]
pub fn linux_catalog(p: &Platform) -> Catalog {
    let Some(dev) = route_iface(p) else { return (Vec::new(), Vec::new()) };
    let up = Persistence::UntilReboot;
    let wifi = p.is_simulated() || std::path::Path::new(&format!("/sys/class/net/{dev}/wireless")).exists();
    let mut tweaks: Vec<Box<dyn Tweak>> = Vec::new();
    if wifi {
        tweaks.push(Box::new(LinuxWifiPower {
            meta: meta(
                "linux.latency.wifi-power",
                "Wi-Fi power saving: off",
                "iw power_save off on the Wi-Fi interface that carries your internet traffic, so the radio doesn't doze between packets (a common source of ping spikes). Runtime only: reconnecting or a reboot puts the driver default back.",
                up,
            ),
            iface: dev.clone(),
        }));
    }
    let levers: Vec<Box<dyn Lever>> = vec![Box::new(Cake {
        meta: meta(
            "linux.latency.cake",
            "Upload shaper (CAKE)",
            "Puts the CAKE queue on the interface that carries your internet traffic, limited to 90% of the measured upload. Your PC then holds the queue instead of the router, which removes most upload bufferbloat. Runtime only; Undo or a reboot restores the default queue.",
            up,
        ),
        iface: dev,
    })];
    (tweaks, levers)
}

// ── Windows upload throttle (QoS policies, actions) ─────────

#[cfg(windows)]
const QOS_ON_PS: &str = r#"
$ErrorActionPreference = 'Stop'
$rate = [uint64]$env:GL_RATE
foreach ($a in ($env:GL_APPS -split ',')) {
  $n = 'GridLock-Throttle-' + ($a -replace '\.exe$', '')
  New-NetQosPolicy -Name $n -AppPathNameMatchCondition $a -ThrottleRateActionBitsPerSecond $rate -NetworkProfile All -PolicyStore ActiveStore | Out-Null
}
"#;
#[cfg(windows)]
const QOS_READ_PS: &str = r#"
$ErrorActionPreference = 'Stop'
$p = @(Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' } | ForEach-Object {
  [pscustomobject]@{ name = [string]$_.Name; app = [string]$_.AppPathNameMatchCondition; bps = [uint64]$_.ThrottleRateAction }
})
ConvertTo-Json -InputObject $p -Compress -Depth 3
"#;
#[cfg(windows)]
const QOS_OFF_PS: &str = r#"
$ErrorActionPreference = 'Stop'
Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' } | ForEach-Object {
  Remove-NetQosPolicy -Name $_.Name -PolicyStore ActiveStore -Confirm:$false
}
@(Get-NetQosPolicy -PolicyStore ActiveStore | Where-Object { $_.Name -like 'GridLock-Throttle-*' }).Count
"#;

#[cfg(windows)]
fn read_qos() -> Result<Vec<QosPolicy>, String> {
    let (out, err, ok) = crate::windows::compat::ps(QOS_READ_PS);
    if !ok {
        return Err(if err.is_empty() { "couldn't read the QoS policies".into() } else { err });
    }
    let t = out.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str::<Value>(t) {
        Ok(Value::Array(_)) => serde_json::from_str(t).map_err(|e| e.to_string()),
        Ok(v @ Value::Object(_)) => serde_json::from_value(v).map(|p| vec![p]).map_err(|e| e.to_string()),
        _ => Err("couldn't parse the QoS policies".into()),
    }
}

/// Remove every GridLock-Throttle-* policy from the ActiveStore.
#[cfg(windows)]
pub fn remove_qos_policies() -> Result<(), String> {
    let (out, err, ok) = crate::windows::compat::ps(QOS_OFF_PS);
    let count = out.lines().last().and_then(|l| l.trim().parse::<usize>().ok());
    if ok && count == Some(0) {
        Ok(())
    } else if err.is_empty() {
        Err(format!("{} GridLock QoS policies are still present", count.map_or("Some".into(), |c| c.to_string())))
    } else {
        Err(err)
    }
}

/// `win.latency.qos-on` with the measured upload in whole Mbit/s.
#[cfg(windows)]
pub fn qos_on(up_mbps: u32) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    let apps = qos_running();
    if apps.is_empty() {
        return Response::err(
            "None of the listed bulk uploaders is running right now, so there is nothing to throttle. Nothing was changed.",
        );
    }
    let m = up_mbps as f64;
    let Some(rate) = qos_rate_bps(m, apps.len()) else {
        return Response::err(format!(
            "85% of {m:.0} Mbps shared by {} app(s) is under {} kbit/s each, too little to pace rather than starve them. Nothing was changed.",
            apps.len(),
            QOS_MIN_BPS / 1000
        ));
    };
    let fail = |why: String| {
        let tail = match remove_qos_policies() {
            Ok(()) => "Every GridLock throttle policy was removed again.".to_string(),
            Err(e) => format!("Removing the policies also failed ({e}); restart Windows to clear them."),
        };
        Response::err(format!("{why}. {tail}"))
    };
    if let Err(e) = remove_qos_policies() {
        return fail(format!("Couldn't clear old policies: {e}"));
    }
    let (_, err, ok) = crate::windows::compat::ps_env(QOS_ON_PS, &[("GL_RATE", &rate.to_string()), ("GL_APPS", &apps.join(","))]);
    if !ok {
        return fail(if err.is_empty() { "Creating the policies failed".into() } else { err });
    }
    match read_qos().and_then(|got| verify_qos(&apps, rate, &got)) {
        Ok(()) => Response::ok(
            format!(
                "Uploads from {} limited to {:.1} Mbps each (one 85% budget of {m:.0} Mbps, shared) until Windows restarts.",
                apps.join(", "),
                rate as f64 / 1e6
            ),
            json!({ "count": apps.len(), "bps": rate }),
        ),
        Err(e) => fail(format!("The policies didn't read back as created: {e}")),
    }
}

/// `/sys/class/net/<dev>/speed` as text. The kernel writes -1 (or nothing)
/// when the card does not report a speed: virtual and Wi-Fi adapters.
pub fn link_speed(sysfs: &str) -> Option<String> {
    sysfs.trim().parse::<i64>().ok().filter(|mbps| *mbps > 0).map(|mbps| format!("{mbps} Mbps"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_speed_the_card_does_not_report_is_left_out() {
        assert_eq!(link_speed("1000\n").as_deref(), Some("1000 Mbps"));
        assert_eq!(link_speed("-1\n"), None);
        assert_eq!(link_speed("0"), None);
        assert_eq!(link_speed(""), None);
    }

    #[test]
    fn caps_and_names() {
        assert_eq!(do_cap_kbps(100.0), Some(10_000));
        assert_eq!(do_cap_kbps(0.0), None);
        assert_eq!(qos_rate_bps(10.0, 2), Some(4_250_000));
        assert_eq!(qos_rate_bps(0.01, 4), None);
        assert_eq!(cake_mbit(40.0), Some(36));
        assert_eq!(cake_mbit(0.5), Some(1));
        assert_eq!(qos_policy_name("obs64.exe"), "GridLock-Throttle-obs64");
        assert_eq!(normalize_autotune("Highly Restricted"), Some("highlyrestricted"));
        assert_eq!(normalize_autotune("weird"), None);
        for a in QOS_APPS {
            assert!(a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'), "{a}");
        }
    }

    #[test]
    fn qos_readback_must_match_exactly() {
        let p = |n: &str, a: &str, b: u64| QosPolicy { name: n.into(), app: a.into(), bps: b };
        let ok = [p("GridLock-Throttle-obs64", "obs64.exe", 1000)];
        assert!(verify_qos(&["obs64.exe"], 1000, &ok).is_ok());
        assert!(verify_qos(&["obs64.exe"], 2000, &ok).is_err());
        assert!(verify_qos(&["obs64.exe", "Dropbox.exe"], 1000, &ok).is_err());
    }

    #[test]
    fn latency_switches_in_simulation() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let io = p.io();
        #[cfg(not(windows))]
        {
            let (tw, lv) = linux_catalog(&p);
            assert_eq!(tw.len(), 1);
            std::fs::create_dir_all(t.path().join("sim")).unwrap();
            std::fs::write(t.path().join("sim/qdisc-eth0"), "fq_codel").unwrap();
            let d = lv[0].desired_for(io, "36").unwrap();
            assert_eq!(d[0].1, Some(TValue::text("cake:36")));
            assert!(lv[0].desired_for(io, "0").is_err());
            std::fs::write(t.path().join("sim/qdisc-eth0"), "htb").unwrap();
            assert!(matches!(lv[0].domain(io), Err(Refusal::Conflict(_))));
        }
        let (_, lv) = win_catalog();
        let d = lv[0].desired_for(io, "100").unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].1, Some(TValue::U32(10_000)));
    }
}
