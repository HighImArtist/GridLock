// ════════════════════════════════════════════════════════════
// WFP KILL SWITCH — user-mode Windows Filtering Platform filters
// ════════════════════════════════════════════════════════════
// Replaces the firewall-rule (`New-NetFirewallRule`) kill switch with real BFE
// filters at the ALE connect layers. NO kernel driver, NO persistent state:
// the engine session is opened with FWPM_SESSION_FLAG_DYNAMIC, so every
// sublayer/filter we add is owned by this session and is removed automatically
// by the Base Filtering Engine the moment the session closes — including app
// crash or force-kill. The machine can never be left locked down.
//
// Filter set (own sublayer, weight-ordered; higher weight wins inside it):
//   PERMIT  loopback (v4+v6)                              weight 12
//   PERMIT  traffic bound to the WireGuard tunnel ifLuid  weight 10
//   PERMIT  UDP to the VPN endpoint(s) from the imported  weight 10
//           .conf files (the encrypted outer tunnel itself)
//   PERMIT  DHCP renewal (UDP remote port 67)             weight 10
//   BLOCK   everything else (v4+v6)                       weight 0
use once_cell::sync::Lazy;
use std::sync::Mutex;
use windows::core::GUID;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FwpmSubLayerAdd0,
    FWPM_CONDITION_FLAGS, FWPM_CONDITION_IP_LOCAL_INTERFACE, FWPM_CONDITION_IP_PROTOCOL,
    FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_CONDITION_IP_REMOTE_PORT, FWPM_DISPLAY_DATA0,
    FWPM_FILTER0, FWPM_FILTER_CONDITION0, FWPM_LAYER_ALE_AUTH_CONNECT_V4,
    FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_SESSION0, FWPM_SESSION_FLAG_DYNAMIC, FWPM_SUBLAYER0,
    FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_CONDITION_FLAG_IS_LOOPBACK, FWP_CONDITION_VALUE0,
    FWP_CONDITION_VALUE0_0, FWP_MATCH_EQUAL, FWP_MATCH_FLAGS_ALL_SET, FWP_UINT16, FWP_UINT32,
    FWP_UINT64, FWP_UINT8, FWP_VALUE0, FWP_VALUE0_0,
};

// Our private sublayer — created inside the dynamic session, max weight so the
// kill-switch verdict (block + targeted permits) is authoritative within it.
// Two sublayer keys used alternately: a re-arm builds the new filter set in a
// fresh session under the OTHER key while the old session (and its block-all)
// is still live, then closes the old one — so re-arming never opens a window
// with no filters. Overlapping sublayers fail closed: a block in either wins.
const SUBLAYER_KEYS: [GUID; 2] = [
    GUID::from_u128(0x6f6b1f96_3a54_4c2e_9b8d_a0c1d2e3f401),
    GUID::from_u128(0x6f6b1f96_3a54_4c2e_9b8d_a0c1d2e3f402),
];

// Engine handle held while the switch is armed. HANDLE is a raw pointer and
// not Send; the BFE engine handle is documented as usable from any thread.
// Live dynamic BFE session + which SUBLAYER_KEYS slot its filters use.
struct Engine(HANDLE, usize);
unsafe impl Send for Engine {}

static KILLSWITCH: Lazy<Mutex<Option<Engine>>> = Lazy::new(|| Mutex::new(None));

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// WireGuard tunnel adapters present right now, by interface LUID.
// GetAdaptersAddresses walks every adapter; the WireGuard driver names its
// virtual NICs "WireGuard Tunnel" in the description.
fn find_tunnel_luids() -> Vec<u64> {
    use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GAA_FLAG_SKIP_UNICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::Networking::WinSock::AF_UNSPEC;

    let flags = GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_SKIP_UNICAST;
    let mut size: u32 = 32 * 1024;
    let mut luids = Vec::new();
    for _ in 0..3 {
        let mut buf = vec![0u8; size as usize];
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC.0 as u32,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            )
        };
        if ret == ERROR_BUFFER_OVERFLOW.0 {
            continue; // size was updated — retry with the bigger buffer
        }
        if ret != ERROR_SUCCESS.0 {
            return luids;
        }
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let a = unsafe { &*cur };
            let desc = unsafe { a.Description.to_string().unwrap_or_default() }.to_lowercase();
            let name = unsafe { a.FriendlyName.to_string().unwrap_or_default() }.to_lowercase();
            if desc.contains("wireguard") || name.contains("wireguard") {
                luids.push(unsafe { a.Luid.Value });
            }
            cur = a.Next;
        }
        break;
    }
    luids
}

// VPN endpoints (IPv4, host byte order + port) parsed from the imported
// WireGuard configs — the encrypted outer tunnel must stay reachable on the
// physical NIC or arming the switch would cut the VPN itself.
// Last endpoint set resolved by `endpoint_addrs` — what the armed filters
// actually permit. Status reads use this instead of resolving again: hostname
// resolution can hang for seconds (and fails outright while the kill switch is
// blocking DNS with no tunnel up).
static LAST_ENDPOINTS: Mutex<Vec<(u32, u16)>> = Mutex::new(Vec::new());

fn endpoint_addrs() -> Vec<(u32, u16)> {
    use std::net::ToSocketAddrs;
    let mut out = Vec::new();
    let dir = crate::watchdog::program_data().join("GridLock").join("vpn");
    let Ok(entries) = std::fs::read_dir(dir) else {
        *LAST_ENDPOINTS.lock().unwrap() = out.clone();
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().map(|x| x.eq_ignore_ascii_case("conf")) != Some(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        for line in text.lines() {
            let line = line.trim();
            if !line.to_lowercase().starts_with("endpoint") {
                continue;
            }
            let Some(host_port) = line.split_once('=').map(|x| x.1).map(str::trim) else { continue };
            // Resolve hostname endpoints too; collect only IPv4 results.
            if let Ok(addrs) = host_port.to_socket_addrs() {
                for a in addrs {
                    if let std::net::SocketAddr::V4(v4) = a {
                        out.push((u32::from(*v4.ip()), v4.port()));
                    }
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    *LAST_ENDPOINTS.lock().unwrap() = out.clone();
    out
}

fn value_u8(v: u8) -> FWP_VALUE0 {
    FWP_VALUE0 { r#type: FWP_UINT8, Anonymous: FWP_VALUE0_0 { uint8: v } }
}

fn cond_u8(field: GUID, v: u8) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_UINT8,
            Anonymous: FWP_CONDITION_VALUE0_0 { uint8: v },
        },
    }
}

fn cond_u16(field: GUID, v: u16) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_UINT16,
            Anonymous: FWP_CONDITION_VALUE0_0 { uint16: v },
        },
    }
}

fn cond_u32(field: GUID, v: u32) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_UINT32,
            Anonymous: FWP_CONDITION_VALUE0_0 { uint32: v },
        },
    }
}

// FWP_UINT64 condition values are passed BY POINTER — the u64 must stay alive
// until FwpmFilterAdd0 returns (it copies the value into BFE).
fn cond_u64(field: GUID, v: &u64) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_UINT64,
            Anonymous: FWP_CONDITION_VALUE0_0 { uint64: v as *const u64 as *mut u64 },
        },
    }
}

fn cond_loopback() -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_FLAGS,
        matchType: FWP_MATCH_FLAGS_ALL_SET,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_UINT32,
            Anonymous: FWP_CONDITION_VALUE0_0 { uint32: FWP_CONDITION_FLAG_IS_LOOPBACK },
        },
    }
}

// Add one filter to our sublayer. `permit` decides the action; `weight` orders
// evaluation inside the sublayer (higher first). Returns the BFE error code.
fn add_filter(
    engine: HANDLE,
    sublayer: GUID,
    layer: GUID,
    name_w: &[u16],
    permit: bool,
    weight: u8,
    conds: &[FWPM_FILTER_CONDITION0],
) -> u32 {
    let mut filter = FWPM_FILTER0 {
        displayData: FWPM_DISPLAY_DATA0 {
            name: windows::core::PWSTR(name_w.as_ptr() as *mut u16),
            description: windows::core::PWSTR::null(),
        },
        ..Default::default()
    };
    filter.layerKey = layer;
    filter.subLayerKey = sublayer;
    filter.weight = value_u8(weight);
    filter.numFilterConditions = conds.len() as u32;
    filter.filterCondition = if conds.is_empty() {
        std::ptr::null_mut()
    } else {
        conds.as_ptr() as *mut FWPM_FILTER_CONDITION0
    };
    filter.action.r#type = if permit { FWP_ACTION_PERMIT } else { FWP_ACTION_BLOCK };
    unsafe { FwpmFilterAdd0(engine, &filter, None, None) }
}

struct ArmReport {
    tunnel_luids: Vec<u64>,
    endpoints: Vec<(u32, u16)>,
}

fn arm(engine: HANDLE, key: GUID) -> Result<ArmReport, String> {
    // Our sublayer, max weight: evaluated before the universal sublayer.
    let name_w = wide("GridLock Kill Switch");
    let sublayer = FWPM_SUBLAYER0 {
        subLayerKey: key,
        displayData: FWPM_DISPLAY_DATA0 {
            name: windows::core::PWSTR(name_w.as_ptr() as *mut u16),
            description: windows::core::PWSTR::null(),
        },
        weight: 0xFFFF,
        ..Default::default()
    };
    let ret = unsafe { FwpmSubLayerAdd0(engine, &sublayer, None) };
    if ret != 0 {
        return Err(format!("FwpmSubLayerAdd0 failed: 0x{ret:08X}"));
    }

    let layers = [FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6];

    // 1) Block everything (both address families) at the lowest weight.
    let block_w = wide("GridLock KS: block all");
    for layer in layers {
        let ret = add_filter(engine, key, layer, &block_w, false, 0, &[]);
        if ret != 0 {
            return Err(format!("block filter failed: 0x{ret:08X}"));
        }
    }

    // 2) Permit loopback so local IPC/127.0.0.1 services keep working.
    let loop_w = wide("GridLock KS: permit loopback");
    for layer in layers {
        let conds = [cond_loopback()];
        let ret = add_filter(engine, key, layer, &loop_w, true, 12, &conds);
        if ret != 0 {
            return Err(format!("loopback permit failed: 0x{ret:08X}"));
        }
    }

    // 3) Permit traffic bound to the WireGuard tunnel interface(s).
    let tunnel_luids = find_tunnel_luids();
    let tun_w = wide("GridLock KS: permit VPN tunnel interface");
    for luid in &tunnel_luids {
        for layer in layers {
            let conds = [cond_u64(FWPM_CONDITION_IP_LOCAL_INTERFACE, luid)];
            let ret = add_filter(engine, key, layer, &tun_w, true, 10, &conds);
            if ret != 0 {
                return Err(format!("tunnel permit failed: 0x{ret:08X}"));
            }
        }
    }

    // 4) Permit the encrypted outer tunnel: UDP to each imported endpoint.
    let endpoints = endpoint_addrs();
    let ep_w = wide("GridLock KS: permit VPN endpoint");
    for (addr, port) in &endpoints {
        let conds = [
            cond_u8(FWPM_CONDITION_IP_PROTOCOL, 17), // UDP
            cond_u32(FWPM_CONDITION_IP_REMOTE_ADDRESS, *addr),
            cond_u16(FWPM_CONDITION_IP_REMOTE_PORT, *port),
        ];
        let ret = add_filter(engine, key, FWPM_LAYER_ALE_AUTH_CONNECT_V4, &ep_w, true, 10, &conds);
        if ret != 0 {
            return Err(format!("endpoint permit failed: 0x{ret:08X}"));
        }
    }

    // 5) Permit DHCP renewal (UDP to server port 67) so the lease survives.
    let dhcp_w = wide("GridLock KS: permit DHCP");
    let conds = [
        cond_u8(FWPM_CONDITION_IP_PROTOCOL, 17),
        cond_u16(FWPM_CONDITION_IP_REMOTE_PORT, 67),
    ];
    let ret = add_filter(engine, key, FWPM_LAYER_ALE_AUTH_CONNECT_V4, &dhcp_w, true, 10, &conds);
    if ret != 0 {
        return Err(format!("DHCP permit failed: 0x{ret:08X}"));
    }

    Ok(ArmReport { tunnel_luids, endpoints })
}

// Open a DYNAMIC BFE session and install the filter set. Idempotent: re-arming
// rebuilds the session so a tunnel that came up after the first arm is picked
// up. Requires elevation (BFE denies filter writes to standard users).
pub fn enable() -> serde_json::Value {
    let mut guard = KILLSWITCH.lock().unwrap();
    // A re-arm keeps the old session (and its filters) live until the new set is
    // fully installed under the other sublayer slot.
    let slot = guard.as_ref().map_or(0, |Engine(_, s)| 1 - s);

    let session_name = wide("GridLock");
    let mut session = FWPM_SESSION0::default();
    session.displayData.name = windows::core::PWSTR(session_name.as_ptr() as *mut u16);
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;

    let mut engine = HANDLE::default();
    // RPC_C_AUTHN_WINNT (10) — standard local BFE authentication.
    let ret = unsafe { FwpmEngineOpen0(None, 10, None, Some(&session), &mut engine) };
    if ret != 0 {
        let err = if ret == 5 {
            "Access denied — the WFP kill switch requires GridLock to run as administrator.".to_string()
        } else {
            format!("FwpmEngineOpen0 failed: 0x{ret:08X}")
        };
        return serde_json::json!({ "ok": false, "armed": guard.is_some(), "error": err });
    }

    match arm(engine, SUBLAYER_KEYS[slot]) {
        Ok(report) => {
            if let Some(Engine(old, _)) = guard.replace(Engine(engine, slot)) {
                // New filters are live — now retire the previous set.
                unsafe { FwpmEngineClose0(old) };
            }
            serde_json::json!({
                "ok": true, "armed": true,
                "tunnel_found": !report.tunnel_luids.is_empty(),
                "tunnel_count": report.tunnel_luids.len(),
                "endpoints": report.endpoints.iter()
                    .map(|(a, p)| format!("{}:{}", std::net::Ipv4Addr::from(*a), p))
                    .collect::<Vec<_>>(),
            })
        }
        Err(e) => {
            // Drop the half-built set (closing a dynamic session strips its
            // filters atomically). A previously armed set stays in force, so a
            // failed re-arm never leaves the machine unprotected.
            unsafe { FwpmEngineClose0(engine) };
            serde_json::json!({ "ok": false, "armed": guard.is_some(), "error": e })
        }
    }
}

// Closing the dynamic session is the disable path — BFE removes our sublayer
// and every filter in it atomically. Nothing persists.
pub fn disable() -> serde_json::Value {
    let mut guard = KILLSWITCH.lock().unwrap();
    if let Some(Engine(h, _)) = guard.take() {
        unsafe { FwpmEngineClose0(h) };
    }
    serde_json::json!({ "ok": true, "armed": false })
}

pub fn is_armed() -> bool {
    KILLSWITCH.lock().unwrap().is_some()
}

// Re-install the filter set if armed — called after a VPN connect so the new
// tunnel interface LUID gets its permit.
/// Returns the re-arm error, if any, so the caller can surface it (the old
/// filter set stays armed when a re-arm fails).
pub fn rearm_if_armed() -> Option<String> {
    if !is_armed() {
        return None;
    }
    let r = enable();
    (r["ok"].as_bool() != Some(true)).then(|| r["error"].as_str().unwrap_or("re-arm failed").to_string())
}

#[tauri::command(async)]
pub fn killswitch_status() -> serde_json::Value {
    let tunnels = find_tunnel_luids();
    serde_json::json!({
        "armed": is_armed(),
        "tunnel_found": !tunnels.is_empty(),
        "tunnel_count": tunnels.len(),
        "endpoints": LAST_ENDPOINTS.lock().unwrap().iter()
            .map(|(a, p)| format!("{}:{}", std::net::Ipv4Addr::from(*a), p))
            .collect::<Vec<_>>(),
    })
}
