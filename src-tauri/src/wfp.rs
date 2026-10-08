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
//           — IPv4 on the V4 layer, IPv6 on the V6 layer
//   PERMIT  DHCP renewal (UDP 67 v4, UDP 547 v6)          weight 10
//   BLOCK   everything else (v4+v6)                       weight 0
//
// Resolve before block: every endpoint is parsed and resolved (DNS) BEFORE any
// filter exists — the block-all filters would stop the lookup itself — and the
// whole set (sublayer, permits, blocks) is then added in ONE BFE transaction,
// so there is never a moment with the blocks live and the permits missing. An
// endpoint that can't be parsed or resolved stops the arm with an error naming
// it; the switch is never reported armed without the permit a VPN needs.
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Mutex, MutexGuard};
use windows::core::GUID;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FwpmSubLayerAdd0, FwpmTransactionAbort0,
    FwpmTransactionBegin0, FwpmTransactionCommit0, FWPM_CONDITION_FLAGS,
    FWPM_CONDITION_IP_LOCAL_INTERFACE, FWPM_CONDITION_IP_PROTOCOL,
    FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_CONDITION_IP_REMOTE_PORT, FWPM_DISPLAY_DATA0,
    FWPM_FILTER0, FWPM_FILTER_CONDITION0, FWPM_LAYER_ALE_AUTH_CONNECT_V4,
    FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_SESSION0, FWPM_SESSION_FLAG_DYNAMIC, FWPM_SUBLAYER0,
    FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_BYTE_ARRAY16, FWP_BYTE_ARRAY16_TYPE,
    FWP_CONDITION_FLAG_IS_LOOPBACK, FWP_CONDITION_VALUE0, FWP_CONDITION_VALUE0_0,
    FWP_MATCH_EQUAL, FWP_MATCH_FLAGS_ALL_SET, FWP_UINT16, FWP_UINT32, FWP_UINT64, FWP_UINT8,
    FWP_VALUE0, FWP_VALUE0_0,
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

// Filter weights inside our sublayer (all filters share it). Every permit must
// outrank the block-all, on both address families.
const W_BLOCK: u8 = 0;
const W_PERMIT: u8 = 10;
const W_LOOPBACK: u8 = 12;

const IPPROTO_UDP: u8 = 17;

// Engine handle held while the switch is armed. HANDLE is a raw pointer and
// not Send; the BFE engine handle is documented as usable from any thread.
// Live dynamic BFE session + which SUBLAYER_KEYS slot its filters use.
struct Engine(HANDLE, usize);
unsafe impl Send for Engine {}

// The live session and the plan it installed: what status reports as permitted,
// and the last-known-good endpoint snapshot a re-arm falls back on.
struct Armed {
    engine: Engine,
    plan: Plan,
}

static KILLSWITCH: Mutex<Option<Armed>> = Mutex::new(None);

// Serialises enable / disable / re-arm. It is held across DNS resolution (which
// can take seconds); status reads only take the short KILLSWITCH lock.
static ARM_OP: Mutex<()> = Mutex::new(());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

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

// ── Endpoint parsing (pure) ─────────────────────────────────────────────────
// VPN endpoints come from the imported WireGuard configs — the encrypted outer
// tunnel must stay reachable on the physical NIC or arming the switch would
// cut the VPN itself.

/// A `[Peer] Endpoint =` value, read the way WireGuard for Windows reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EndpointTarget {
    /// IPv4 literal or bracketed IPv6 literal — no DNS needed.
    Literal(SocketAddr),
    /// Hostname (lower-cased) + port — resolved before any filter is added.
    Host(String, u16),
}

/// Every `Endpoint` value in the `[Peer]` sections of a config, as written
/// (trimmed). `#` starts a comment anywhere on a line, keys are
/// case-insensitive, and an Endpoint outside `[Peer]` is not used by WireGuard.
fn endpoint_values(text: &str) -> Vec<String> {
    let mut in_peer = false;
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_peer = line.eq_ignore_ascii_case("[Peer]");
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if in_peer && k.trim().eq_ignore_ascii_case("endpoint") {
            out.push(v.trim().to_string());
        }
    }
    out
}

/// v4-mapped IPv6 (`::ffff:a.b.c.d`) traffic is classified at the IPv4 layer, so
/// it is permitted there as the plain IPv4 address. IPv6 scope/flow info is
/// dropped: the remote-address condition matches the address bytes only.
fn canonical(a: SocketAddr) -> SocketAddr {
    match a {
        SocketAddr::V4(_) => a,
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => SocketAddr::new(IpAddr::V6(*v6.ip()), v6.port()),
        },
    }
}

/// Parse one Endpoint value: `1.2.3.4:51820`, `[2001:db8::1]:51820` (optional
/// `%zone`), or `host.name:51820`. Errors complete the sentence
/// `Endpoint "<value>" …`.
fn parse_endpoint(v: &str) -> Result<EndpointTarget, String> {
    if v.is_empty() {
        return Err("is empty".into());
    }
    if v.chars().any(char::is_whitespace) {
        return Err("contains whitespace".into());
    }
    let Some((host, port)) = v.rsplit_once(':') else {
        return Err("has no :port".into());
    };
    let port = match port.parse::<u16>() {
        Ok(p) if p > 0 => p,
        _ => return Err("has an invalid port (must be 1-65535)".into()),
    };
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        let addr = inner.split('%').next().unwrap_or("");
        return match addr.parse::<Ipv6Addr>() {
            Ok(ip) => Ok(EndpointTarget::Literal(canonical(SocketAddr::new(IpAddr::V6(ip), port)))),
            Err(_) => Err("has brackets around something that is not an IPv6 address".into()),
        };
    }
    if host.contains(':') {
        return Err("is an IPv6 address without brackets — write it as [address]:port".into());
    }
    if host.is_empty() {
        return Err("has no host".into());
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(EndpointTarget::Literal(SocketAddr::new(IpAddr::V4(ip), port)));
    }
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')) {
        return Err("has an invalid host name".into());
    }
    Ok(EndpointTarget::Host(host.to_ascii_lowercase(), port))
}

/// Import-time check: every `[Peer] Endpoint` must be one WireGuard — and the
/// kill switch — can use. The error names the offending value.
pub fn validate_endpoints(text: &str) -> Result<(), String> {
    for v in endpoint_values(text) {
        parse_endpoint(&v).map_err(|e| format!("[Peer] Endpoint \"{v}\" {e}"))?;
    }
    Ok(())
}

/// Replace each hostname `[Peer] Endpoint` with an address from `snap` (what the
/// armed filters permit), keeping every other line as written. Ok(None) when
/// the config has no hostname endpoints. Pure; unit-tested.
fn pin_endpoints(text: &str, snap: &Snapshot) -> Result<Option<String>, String> {
    let mut in_peer = false;
    let mut changed = false;
    let mut out = Vec::new();
    for raw in text.lines() {
        let (body, comment) = match raw.find('#') {
            Some(i) => (&raw[..i], Some(&raw[i..])),
            None => (raw, None),
        };
        let line = body.trim();
        if line.starts_with('[') {
            in_peer = line.eq_ignore_ascii_case("[Peer]");
        } else if in_peer {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("endpoint") {
                    if let Ok(EndpointTarget::Host(h, p)) = parse_endpoint(v.trim()) {
                        let key = format!("{h}:{p}");
                        let Some(addr) = snap.get(&key).and_then(|a| a.first()) else {
                            return Err(format!(
                                "{key} has no address the kill switch permits. Disarm it, connect, then arm it again."
                            ));
                        };
                        out.push(match comment {
                            Some(c) => format!("Endpoint = {addr} {c}"),
                            None => format!("Endpoint = {addr}"),
                        });
                        changed = true;
                        continue;
                    }
                }
            }
        }
        out.push(raw.to_string());
    }
    Ok(changed.then(|| out.join("\r\n") + "\r\n"))
}

/// While the kill switch is armed, DNS is blocked until a tunnel is up, so
/// WireGuard can't resolve a hostname endpoint itself. Returns the config with
/// hostnames replaced by the addresses the live filters already permit;
/// Ok(None) when not armed or nothing needs pinning.
pub fn pin_endpoints_if_armed(text: &str) -> Result<Option<String>, String> {
    let guard = lock(&KILLSWITCH);
    match guard.as_ref() {
        Some(armed) => pin_endpoints(text, &armed.plan.snapshot),
        None => Ok(None),
    }
}

// ── Lookups: configs → addresses ────────────────────────────────────────────

/// What a configured endpoint resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// Usable addresses: an IP literal, or a hostname's fresh DNS answer.
    Addrs(Vec<SocketAddr>),
    /// A hostname lookup failed or returned nothing (the reason).
    Unresolved(String),
    /// The Endpoint line or the config itself is unusable (the reason).
    Invalid(String),
}

/// One configured endpoint and its outcome — the input of `plan`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Lookup {
    /// Config file name, for messages.
    conf: String,
    /// `host:port` for hostnames (also the snapshot key), the address for
    /// literals, or the value as written when it is invalid.
    endpoint: String,
    is_host: bool,
    outcome: Outcome,
}

/// A config's name and its text (or why it couldn't be read).
type ConfText = (String, Result<String, String>);

/// Hostnames the configs need resolved (deduplicated).
fn hostnames(confs: &[ConfText]) -> BTreeSet<(String, u16)> {
    confs
        .iter()
        .filter_map(|(_, text)| text.as_ref().ok())
        .flat_map(|text| endpoint_values(text))
        .filter_map(|v| match parse_endpoint(&v) {
            Ok(EndpointTarget::Host(h, p)) => Some((h, p)),
            _ => None,
        })
        .collect()
}

/// Configs + DNS answers → one Lookup per Endpoint line. Pure: `dns` holds the
/// outcome for every hostname (a missing entry counts as unresolved).
fn lookups(confs: &[ConfText], dns: &BTreeMap<(String, u16), Outcome>) -> Vec<Lookup> {
    let mut out = Vec::new();
    for (conf, text) in confs {
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                out.push(Lookup {
                    conf: conf.clone(),
                    endpoint: String::new(),
                    is_host: false,
                    outcome: Outcome::Invalid(format!("could not be read ({e})")),
                });
                continue;
            }
        };
        for v in endpoint_values(text) {
            let lookup = match parse_endpoint(&v) {
                Ok(EndpointTarget::Literal(a)) => Lookup {
                    conf: conf.clone(),
                    endpoint: a.to_string(),
                    is_host: false,
                    outcome: Outcome::Addrs(vec![a]),
                },
                Ok(EndpointTarget::Host(h, p)) => Lookup {
                    conf: conf.clone(),
                    endpoint: format!("{h}:{p}"),
                    is_host: true,
                    outcome: dns
                        .get(&(h, p))
                        .cloned()
                        .unwrap_or_else(|| Outcome::Unresolved("not looked up".into())),
                },
                Err(why) => Lookup {
                    conf: conf.clone(),
                    endpoint: v.clone(),
                    is_host: false,
                    outcome: Outcome::Invalid(format!("Endpoint \"{v}\" {why}")),
                },
            };
            out.push(lookup);
        }
    }
    out
}

fn vpn_dir() -> std::path::PathBuf {
    crate::watchdog::program_data().join("GridLock").join("vpn")
}

// Every imported .conf, sorted by name. No folder = nothing imported yet.
fn read_confs() -> Vec<ConfText> {
    let dir = vpn_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => return vec![(dir.display().to_string(), Err(e.to_string()))],
    };
    let mut confs: Vec<ConfText> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("conf")) == Some(true))
        .map(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            (name, std::fs::read_to_string(&p).map_err(|e| e.to_string()))
        })
        .collect();
    confs.sort_by(|a, b| a.0.cmp(&b.0));
    confs
}

// Resolve a hostname to every address of BOTH families (WireGuard picks one
// at tunnel start; DNS may hand it either).
fn resolve_host(host: &str, port: u16) -> Outcome {
    use std::net::ToSocketAddrs;
    match (host, port).to_socket_addrs() {
        Ok(it) => {
            let mut v: Vec<SocketAddr> = it.map(canonical).collect();
            v.sort_unstable();
            v.dedup();
            if v.is_empty() {
                Outcome::Unresolved("no addresses returned".into())
            } else {
                Outcome::Addrs(v)
            }
        }
        Err(e) => Outcome::Unresolved(e.to_string()),
    }
}

// Read every config and resolve its hostnames (in parallel, so N slow lookups
// cost one timeout, not N). Runs while NO filter of the new set exists yet.
fn collect_lookups() -> Vec<Lookup> {
    let confs = read_confs();
    let hosts = hostnames(&confs);
    let dns: BTreeMap<(String, u16), Outcome> = std::thread::scope(|s| {
        let jobs: Vec<_> = hosts
            .iter()
            .map(|(h, p)| (h, *p, s.spawn(move || resolve_host(h, *p))))
            .collect();
        jobs.into_iter()
            .map(|(h, p, j)| {
                let o = j
                    .join()
                    .unwrap_or_else(|_| Outcome::Unresolved("resolver thread failed".into()));
                ((h.clone(), p), o)
            })
            .collect()
    });
    lookups(&confs, &dns)
}

// ── Plan (pure): lookups → the full filter set, or why it can't be built ────

/// Hostname `host:port` → the addresses last permitted for it.
type Snapshot = BTreeMap<String, Vec<SocketAddr>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// IP literal in the config.
    Literal,
    /// Fresh DNS answer.
    Dns,
    /// Fresh lookup failed while armed — last-known-good addresses reused.
    Snapshot,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Literal => "literal",
            Source::Dns => "dns",
            Source::Snapshot => "snapshot",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HostEntry {
    endpoint: String,
    source: Source,
    addrs: Vec<SocketAddr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    V4,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    BlockAll,
    Loopback,
    Tunnel(u64),
    Endpoint(SocketAddr),
    Dhcp,
}

impl Rule {
    fn permit(self) -> bool {
        !matches!(self, Rule::BlockAll)
    }
    fn weight(self) -> u8 {
        match self {
            Rule::BlockAll => W_BLOCK,
            Rule::Loopback => W_LOOPBACK,
            Rule::Tunnel(_) | Rule::Endpoint(_) | Rule::Dhcp => W_PERMIT,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Rule::BlockAll => "GridLock KS: block all",
            Rule::Loopback => "GridLock KS: permit loopback",
            Rule::Tunnel(_) => "GridLock KS: permit VPN tunnel interface",
            Rule::Endpoint(_) => "GridLock KS: permit VPN endpoint",
            Rule::Dhcp => "GridLock KS: permit DHCP",
        }
    }
}

/// DHCP server port a client sends to: 67 (DHCPv4), 547 (DHCPv6).
fn dhcp_port(layer: Layer) -> u16 {
    match layer {
        Layer::V4 => 67,
        Layer::V6 => 547,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FilterSpec {
    layer: Layer,
    rule: Rule,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Plan {
    filters: Vec<FilterSpec>,
    /// Every permitted outer-tunnel address (sorted, deduplicated).
    endpoints: Vec<SocketAddr>,
    /// Per configured endpoint: where its addresses came from.
    hosts: Vec<HostEntry>,
    /// Hostname → addresses, the fallback for the next re-arm.
    snapshot: Snapshot,
    /// Hostnames whose fresh lookup failed and the snapshot was used instead.
    snapshot_used: Vec<String>,
    tunnel_count: usize,
    /// Non-fatal caveats about this filter set.
    warning: Option<String>,
}

/// Build the whole filter set from resolved endpoints. `snapshot` is `Some`
/// only while already armed (a re-arm): then a hostname whose fresh lookup
/// failed — DNS is blocked with no tunnel up — keeps its last-known addresses.
/// Any endpoint left without an address is an error naming it; nothing is
/// silently dropped.
fn plan(
    lookups: &[Lookup],
    snapshot: Option<&Snapshot>,
    tunnel_luids: &[u64],
) -> Result<Plan, Vec<String>> {
    let mut problems = Vec::new();
    let mut hosts: BTreeMap<String, HostEntry> = BTreeMap::new();
    let mut next_snapshot = Snapshot::new();
    let mut snapshot_used: Vec<String> = Vec::new();

    for l in lookups {
        let fresh = match &l.outcome {
            Outcome::Invalid(why) => {
                problems.push(format!("{}: {why}", l.conf));
                continue;
            }
            Outcome::Addrs(a) if !a.is_empty() => Ok(a.clone()),
            Outcome::Addrs(_) => Err("no addresses returned".to_string()),
            Outcome::Unresolved(why) => Err(why.clone()),
        };
        let (source, addrs) = match fresh {
            Ok(a) => (if l.is_host { Source::Dns } else { Source::Literal }, a),
            Err(why) => match snapshot.and_then(|s| s.get(&l.endpoint)).filter(|a| !a.is_empty()) {
                Some(a) => {
                    if !snapshot_used.contains(&l.endpoint) {
                        snapshot_used.push(l.endpoint.clone());
                    }
                    (Source::Snapshot, a.clone())
                }
                None => {
                    let fallback = if snapshot.is_some() { " and there is no last-known address for it" } else { "" };
                    problems.push(format!("{}: could not resolve {} ({why}){fallback}", l.conf, l.endpoint));
                    continue;
                }
            },
        };
        if l.is_host {
            next_snapshot.insert(l.endpoint.clone(), addrs.clone());
        }
        hosts.entry(l.endpoint.clone()).or_insert(HostEntry {
            endpoint: l.endpoint.clone(),
            source,
            addrs,
        });
    }
    if !problems.is_empty() {
        return Err(problems);
    }

    let mut endpoints: Vec<SocketAddr> =
        hosts.values().flat_map(|h| h.addrs.iter().copied()).collect();
    endpoints.sort_unstable();
    endpoints.dedup();

    let both = [Layer::V4, Layer::V6];
    let mut filters = Vec::new();
    for layer in both {
        filters.push(FilterSpec { layer, rule: Rule::BlockAll });
        filters.push(FilterSpec { layer, rule: Rule::Loopback });
    }
    for &luid in tunnel_luids {
        for layer in both {
            filters.push(FilterSpec { layer, rule: Rule::Tunnel(luid) });
        }
    }
    for &ep in &endpoints {
        let layer = if ep.is_ipv4() { Layer::V4 } else { Layer::V6 };
        filters.push(FilterSpec { layer, rule: Rule::Endpoint(ep) });
    }
    for layer in both {
        filters.push(FilterSpec { layer, rule: Rule::Dhcp });
    }

    let mut warnings = Vec::new();
    if endpoints.is_empty() {
        warnings.push(
            "No VPN endpoint was found in the imported configs, so the encrypted tunnel itself has \
             no permit: no VPN can connect (or stay connected) while armed."
                .to_string(),
        );
    }
    if !snapshot_used.is_empty() {
        warnings.push(format!(
            "Fresh DNS lookup failed for {} — using the last-known address(es). If the server's \
             address changed, disarm, connect, then re-arm.",
            snapshot_used.join(", ")
        ));
    }

    Ok(Plan {
        filters,
        endpoints,
        hosts: hosts.into_values().collect(),
        snapshot: next_snapshot,
        snapshot_used,
        tunnel_count: tunnel_luids.len(),
        warning: (!warnings.is_empty()).then(|| warnings.join(" ")),
    })
}

/// User-facing error when `plan` refuses: names every unusable endpoint.
fn plan_error(problems: &[String], rearm: bool, folder: &str) -> String {
    let head = if rearm {
        "Kill switch not updated — the previous filter set stays in force."
    } else {
        "Kill switch NOT armed."
    };
    let n = problems.len();
    format!(
        "{head} No permit could be built for {n} VPN endpoint{}: {}. Without it that VPN could not \
         connect while armed. Check your connection/DNS, or fix or remove the config in {folder}, \
         then try again.",
        if n == 1 { "" } else { "s" },
        problems.join("; ")
    )
}

fn plan_json(p: &Plan) -> serde_json::Value {
    serde_json::json!({
        "endpoints": p.endpoints.iter().map(SocketAddr::to_string).collect::<Vec<_>>(),
        "endpoint_hosts": p.hosts.iter().map(|h| serde_json::json!({
            "endpoint": h.endpoint,
            "source": h.source.as_str(),
            "addrs": h.addrs.iter().map(SocketAddr::to_string).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "snapshot_used": p.snapshot_used,
        "warning": p.warning,
    })
}

// ── WFP install ─────────────────────────────────────────────────────────────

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

// FWP_BYTE_ARRAY16 values are passed by pointer too (same lifetime rule).
fn cond_bytes16(field: GUID, v: &FWP_BYTE_ARRAY16) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_BYTE_ARRAY16_TYPE,
            Anonymous: FWP_CONDITION_VALUE0_0 {
                byteArray16: v as *const FWP_BYTE_ARRAY16 as *mut FWP_BYTE_ARRAY16,
            },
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

/// IPv4 remote-address condition value (FWP_UINT32): the address as a
/// host-order integer, 1.2.3.4 → 0x01020304.
fn v4_value(ip: &Ipv4Addr) -> u32 {
    u32::from(*ip)
}

/// IPv6 remote-address condition value (FWP_BYTE_ARRAY16): the 16 address
/// bytes in network order, exactly as written (2001:db8:: → 20 01 0d b8 …).
fn v6_bytes(ip: &Ipv6Addr) -> [u8; 16] {
    ip.octets()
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

// Our sublayer, max weight: evaluated before the universal sublayer.
fn add_sublayer(engine: HANDLE, key: GUID) -> Result<(), String> {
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
    Ok(())
}

fn add_spec(engine: HANDLE, key: GUID, f: &FilterSpec) -> Result<(), String> {
    let layer = match f.layer {
        Layer::V4 => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        Layer::V6 => FWPM_LAYER_ALE_AUTH_CONNECT_V6,
    };
    let name_w = wide(f.rule.name());
    let udp = cond_u8(FWPM_CONDITION_IP_PROTOCOL, IPPROTO_UDP);
    // Values passed by pointer live in these locals until FwpmFilterAdd0 returns.
    let luid: u64;
    let v6: FWP_BYTE_ARRAY16;
    let conds: Vec<FWPM_FILTER_CONDITION0> = match (f.rule, f.layer) {
        (Rule::BlockAll, _) => Vec::new(),
        (Rule::Loopback, _) => vec![cond_loopback()],
        (Rule::Tunnel(l), _) => {
            luid = l;
            vec![cond_u64(FWPM_CONDITION_IP_LOCAL_INTERFACE, &luid)]
        }
        (Rule::Endpoint(SocketAddr::V4(a)), Layer::V4) => vec![
            udp,
            cond_u32(FWPM_CONDITION_IP_REMOTE_ADDRESS, v4_value(a.ip())),
            cond_u16(FWPM_CONDITION_IP_REMOTE_PORT, a.port()),
        ],
        (Rule::Endpoint(SocketAddr::V6(a)), Layer::V6) => {
            v6 = FWP_BYTE_ARRAY16 { byteArray16: v6_bytes(a.ip()) };
            vec![
                udp,
                cond_bytes16(FWPM_CONDITION_IP_REMOTE_ADDRESS, &v6),
                cond_u16(FWPM_CONDITION_IP_REMOTE_PORT, a.port()),
            ]
        }
        (Rule::Endpoint(a), _) => return Err(format!("endpoint {a} planned on the wrong IP layer")),
        (Rule::Dhcp, l) => vec![udp, cond_u16(FWPM_CONDITION_IP_REMOTE_PORT, dhcp_port(l))],
    };
    let ret = add_filter(engine, key, layer, &name_w, f.rule.permit(), f.rule.weight(), &conds);
    if ret != 0 {
        return Err(format!("{} filter failed: 0x{ret:08X}", f.rule.name()));
    }
    Ok(())
}

// Add the sublayer and every filter in ONE transaction: BFE applies all of it
// at commit, or none of it.
fn install(engine: HANDLE, key: GUID, filters: &[FilterSpec]) -> Result<(), String> {
    let ret = unsafe { FwpmTransactionBegin0(engine, 0) };
    if ret != 0 {
        return Err(format!("FwpmTransactionBegin0 failed: 0x{ret:08X}"));
    }
    let added = add_sublayer(engine, key)
        .and_then(|()| filters.iter().try_for_each(|f| add_spec(engine, key, f)));
    if let Err(e) = added {
        unsafe { FwpmTransactionAbort0(engine) };
        return Err(e);
    }
    let ret = unsafe { FwpmTransactionCommit0(engine) };
    if ret != 0 {
        return Err(format!("FwpmTransactionCommit0 failed: 0x{ret:08X}"));
    }
    Ok(())
}

// Open a DYNAMIC BFE session and install the filter set. Idempotent: re-arming
// rebuilds the session so a tunnel that came up after the first arm is picked
// up. Requires elevation (BFE denies filter writes to standard users).
pub fn enable() -> serde_json::Value {
    let _op = lock(&ARM_OP);
    enable_locked()
}

fn enable_locked() -> serde_json::Value {
    // A re-arm keeps the old session (and its filters) live until the new set is
    // fully installed under the other sublayer slot. Only while armed is there a
    // last-known-good snapshot to fall back on.
    let (slot, snapshot) = match &*lock(&KILLSWITCH) {
        Some(a) => (1 - a.engine.1, Some(a.plan.snapshot.clone())),
        None => (0, None),
    };
    let rearm = snapshot.is_some();

    // 1) Resolve before block: everything that may need the network happens
    //    while no filter of the new set exists.
    let lookups = collect_lookups();
    let tunnel_luids = find_tunnel_luids();
    let plan = match plan(&lookups, snapshot.as_ref(), &tunnel_luids) {
        Ok(p) => p,
        Err(problems) => {
            let folder = vpn_dir().display().to_string();
            return serde_json::json!({
                "ok": false, "armed": rearm,
                "error": plan_error(&problems, rearm, &folder),
                "endpoint_errors": problems,
                "config_dir": folder,
            });
        }
    };

    // 2) Install the complete set atomically in a fresh dynamic session.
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
        return serde_json::json!({ "ok": false, "armed": rearm, "error": err });
    }

    if let Err(e) = install(engine, SUBLAYER_KEYS[slot], &plan.filters) {
        // Drop the half-built set (closing a dynamic session strips its
        // filters atomically). A previously armed set stays in force, so a
        // failed re-arm never leaves the machine unprotected.
        unsafe { FwpmEngineClose0(engine) };
        return serde_json::json!({ "ok": false, "armed": rearm, "error": e });
    }

    let mut out = plan_json(&plan);
    out["ok"] = true.into();
    out["armed"] = true.into();
    out["tunnel_found"] = (plan.tunnel_count > 0).into();
    out["tunnel_count"] = plan.tunnel_count.into();
    let old = lock(&KILLSWITCH).replace(Armed { engine: Engine(engine, slot), plan });
    if let Some(Armed { engine: Engine(old, _), .. }) = old {
        // New filters are live — now retire the previous set.
        unsafe { FwpmEngineClose0(old) };
    }
    out
}

// Closing the dynamic session is the disable path — BFE removes our sublayer
// and every filter in it atomically. Nothing persists.
pub fn disable() -> serde_json::Value {
    let _op = lock(&ARM_OP);
    let armed = lock(&KILLSWITCH).take();
    if let Some(Armed { engine: Engine(h, _), .. }) = armed {
        unsafe { FwpmEngineClose0(h) };
    }
    serde_json::json!({ "ok": true, "armed": false })
}

// Re-install the filter set if armed — called after a VPN connect so the new
// tunnel interface LUID gets its permit.
/// Returns the re-arm error, if any, so the caller can surface it (the old
/// filter set stays armed when a re-arm fails).
pub fn rearm_if_armed() -> Option<String> {
    let _op = lock(&ARM_OP);
    if lock(&KILLSWITCH).is_none() {
        return None;
    }
    let r = enable_locked();
    (r["ok"].as_bool() != Some(true)).then(|| r["error"].as_str().unwrap_or("re-arm failed").to_string())
}

// Status reports what the LIVE filters permit (nothing while disarmed) — it
// never resolves anything: hostname lookups can hang for seconds and fail
// outright while the switch is blocking DNS with no tunnel up.
#[tauri::command(async)]
pub fn killswitch_status() -> serde_json::Value {
    let tunnels = find_tunnel_luids();
    let (armed, mut out) = match &*lock(&KILLSWITCH) {
        Some(a) => (true, plan_json(&a.plan)),
        None => (false, plan_json(&Plan::default())),
    };
    out["armed"] = armed.into();
    out["tunnel_found"] = (!tunnels.is_empty()).into();
    out["tunnel_count"] = tunnels.len().into();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_validation_names_the_bad_endpoint() {
        let ok = "[Interface]\nPrivateKey = k\n[Peer]\nEndpoint = [2001:db8::1]:51820\n[Peer]\nEndpoint = vpn.example.com:51820\n";
        assert!(validate_endpoints(ok).is_ok());
        let bad = "[Peer]\nEndpoint = 1.2.3.4:51820\n[Peer]\nEndpoint = 2001:db8::1:51820\n";
        let e = validate_endpoints(bad).unwrap_err();
        assert!(e.contains("2001:db8::1:51820") && e.contains("without brackets"), "{e}");
    }

    #[test]
    fn hostname_endpoints_are_pinned_to_permitted_addresses() {
        let text = "[Interface]\nPrivateKey = k # keep\n\n[Peer]\nPublicKey = p\nEndpoint = VPN.example.com:51820 # home\nAllowedIPs = 0.0.0.0/0\n";
        let mut snap = Snapshot::new();
        snap.insert("vpn.example.com:51820".into(), vec!["[2001:db8::7]:51820".parse().unwrap(), "203.0.113.9:51820".parse().unwrap()]);
        let pinned = pin_endpoints(text, &snap).unwrap().unwrap();
        assert!(pinned.contains("Endpoint = [2001:db8::7]:51820 # home"), "{pinned}");
        assert!(pinned.contains("PrivateKey = k # keep") && pinned.contains("AllowedIPs = 0.0.0.0/0"));
        assert!(!pinned.contains("example.com"));
        // IP literals need nothing; an unpermitted hostname is refused, not leaked to DNS.
        assert_eq!(pin_endpoints("[Peer]\nEndpoint = 1.2.3.4:51820\n", &snap).unwrap(), None);
        let e = pin_endpoints("[Peer]\nEndpoint = other.example:51820\n", &snap).unwrap_err();
        assert!(e.contains("other.example:51820"), "{e}");
        // An Endpoint outside [Peer] isn't WireGuard's and is left alone.
        assert_eq!(pin_endpoints("[Interface]\nEndpoint = x.example:1\n", &Snapshot::new()).unwrap(), None);
    }

    fn sa(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    fn conf(name: &str, text: &str) -> ConfText {
        (name.to_string(), Ok(text.to_string()))
    }

    fn host_lookup(conf: &str, ep: &str, outcome: Outcome) -> Lookup {
        Lookup { conf: conf.into(), endpoint: ep.into(), is_host: true, outcome }
    }

    fn literal_lookup(conf: &str, a: &str) -> Lookup {
        Lookup { conf: conf.into(), endpoint: a.into(), is_host: false, outcome: Outcome::Addrs(vec![sa(a)]) }
    }

    fn endpoint_filters(p: &Plan) -> Vec<(Layer, SocketAddr)> {
        p.filters
            .iter()
            .filter_map(|f| match f.rule {
                Rule::Endpoint(a) => Some((f.layer, a)),
                _ => None,
            })
            .collect()
    }

    // ── endpoint line parsing ──

    #[test]
    fn endpoint_values_reads_peer_lines_only() {
        let text = "\
[Interface]
PrivateKey = x
Endpoint = 9.9.9.9:1   # not a peer field
  [Peer]
PublicKey = y
  endpoint   =   1.2.3.4:51820   # trailing comment
# Endpoint = 5.5.5.5:1
EndpointX = 6.6.6.6:1
[peer]
ENDPOINT=[2001:db8::1]:51820
";
        assert_eq!(endpoint_values(text), vec!["1.2.3.4:51820", "[2001:db8::1]:51820"]);
    }

    #[test]
    fn parses_ipv4_ipv6_and_hostnames() {
        assert_eq!(parse_endpoint("1.2.3.4:51820"), Ok(EndpointTarget::Literal(sa("1.2.3.4:51820"))));
        assert_eq!(
            parse_endpoint("[2001:db8::1]:51820"),
            Ok(EndpointTarget::Literal(sa("[2001:db8::1]:51820")))
        );
        // Zone ids are allowed by WireGuard; the permit matches the address.
        assert_eq!(
            parse_endpoint("[fe80::1%12]:443"),
            Ok(EndpointTarget::Literal(sa("[fe80::1]:443")))
        );
        // v4-mapped IPv6 is permitted as IPv4 (that is the layer it hits).
        assert_eq!(
            parse_endpoint("[::ffff:1.2.3.4]:51820"),
            Ok(EndpointTarget::Literal(sa("1.2.3.4:51820")))
        );
        assert_eq!(
            parse_endpoint("VPN.Example.com:51820"),
            Ok(EndpointTarget::Host("vpn.example.com".into(), 51820))
        );
        assert_eq!(parse_endpoint("my_host-1:1"), Ok(EndpointTarget::Host("my_host-1".into(), 1)));
        assert_eq!(parse_endpoint("1.2.3.4:65535"), Ok(EndpointTarget::Literal(sa("1.2.3.4:65535"))));
    }

    #[test]
    fn rejects_malformed_endpoints() {
        for bad in [
            "",
            "1.2.3.4",
            "1.2.3.4:",
            "1.2.3.4:0",
            "1.2.3.4:65536",
            "1.2.3.4:port",
            ":51820",
            "2001:db8::1:51820",   // unbracketed IPv6 — WireGuard rejects it too
            "[vpn.example.com]:51820",
            "[]:51820",
            "vpn example.com:51820",
            "vpn/example.com:51820",
        ] {
            assert!(parse_endpoint(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(parse_endpoint("2001:db8::1:51820").unwrap_err().contains("brackets"));
    }

    #[test]
    fn lookups_wire_parsing_and_dns() {
        let confs = vec![
            conf("a.conf", "[Peer]\nEndpoint = vpn.example.com:51820\n"),
            conf("b.conf", "[Peer]\nEndpoint = [2001:db8::7]:4500\n[Peer]\nEndpoint = 2001:db8::7:4500\n"),
            ("c.conf".to_string(), Err("access denied".to_string())),
            conf("d.conf", "[Interface]\nPrivateKey = x\n"), // listening peer: no endpoint
        ];
        assert_eq!(
            hostnames(&confs).into_iter().collect::<Vec<_>>(),
            vec![("vpn.example.com".to_string(), 51820)]
        );
        let mut dns = BTreeMap::new();
        dns.insert(("vpn.example.com".to_string(), 51820), Outcome::Addrs(vec![sa("1.2.3.4:51820")]));
        let l = lookups(&confs, &dns);
        assert_eq!(l.len(), 4);
        assert_eq!(l[0], host_lookup("a.conf", "vpn.example.com:51820", Outcome::Addrs(vec![sa("1.2.3.4:51820")])));
        assert_eq!(l[1], literal_lookup("b.conf", "[2001:db8::7]:4500"));
        assert!(matches!(&l[2].outcome, Outcome::Invalid(w) if w.contains("2001:db8::7:4500") && w.contains("brackets")));
        assert!(matches!(&l[3].outcome, Outcome::Invalid(w) if w.contains("could not be read")));
        // A hostname with no DNS entry counts as unresolved, never as "no endpoint".
        let l = lookups(&confs[..1], &BTreeMap::new());
        assert!(matches!(l[0].outcome, Outcome::Unresolved(_)));
    }

    // ── resolve-before-block planning ──

    #[test]
    fn plan_permits_both_families_on_matching_layers() {
        let lookups = vec![
            literal_lookup("v4.conf", "1.2.3.4:51820"),
            literal_lookup("v6.conf", "[2001:db8::1]:51820"),
            host_lookup(
                "dual.conf",
                "vpn.example.com:443",
                Outcome::Addrs(vec![sa("5.6.7.8:443"), sa("[2001:db8::2]:443")]),
            ),
        ];
        let p = plan(&lookups, None, &[42]).expect("plan");
        let eps = endpoint_filters(&p);
        assert!(eps.contains(&(Layer::V4, sa("1.2.3.4:51820"))));
        assert!(eps.contains(&(Layer::V4, sa("5.6.7.8:443"))));
        assert!(eps.contains(&(Layer::V6, sa("[2001:db8::1]:51820"))));
        assert!(eps.contains(&(Layer::V6, sa("[2001:db8::2]:443"))));
        for (layer, a) in &eps {
            assert_eq!(*layer == Layer::V4, a.is_ipv4(), "{a} on the wrong layer");
        }
        assert_eq!(p.endpoints.len(), 4);
        // Block-all on both families, and every permit outranks it on both.
        for layer in [Layer::V4, Layer::V6] {
            assert!(p.filters.contains(&FilterSpec { layer, rule: Rule::BlockAll }));
            assert!(p.filters.contains(&FilterSpec { layer, rule: Rule::Loopback }));
            assert!(p.filters.contains(&FilterSpec { layer, rule: Rule::Tunnel(42) }));
            assert!(p.filters.contains(&FilterSpec { layer, rule: Rule::Dhcp }));
        }
        for f in &p.filters {
            if f.rule.permit() {
                assert!(f.rule.weight() > W_BLOCK, "{:?} must outrank block-all", f.rule);
            } else {
                assert_eq!(f.rule, Rule::BlockAll);
            }
        }
        assert_eq!(p.tunnel_count, 1);
        assert!(p.snapshot_used.is_empty());
        assert_eq!(p.warning, None);
        assert_eq!(p.snapshot.get("vpn.example.com:443").map(Vec::len), Some(2));
        assert_eq!(p.hosts.iter().find(|h| h.endpoint == "vpn.example.com:443").unwrap().source, Source::Dns);
    }

    #[test]
    fn plan_refuses_unresolved_or_invalid_endpoints_on_first_arm() {
        let lookups = vec![
            literal_lookup("ok.conf", "1.2.3.4:51820"),
            host_lookup("home.conf", "vpn.example.com:51820", Outcome::Unresolved("No such host is known.".into())),
            Lookup {
                conf: "bad.conf".into(),
                endpoint: "2001:db8::1:51820".into(),
                is_host: false,
                outcome: Outcome::Invalid("Endpoint \"2001:db8::1:51820\" is an IPv6 address without brackets".into()),
            },
        ];
        let problems = plan(&lookups, None, &[]).unwrap_err();
        assert_eq!(problems.len(), 2);
        assert!(problems[0].contains("home.conf") && problems[0].contains("vpn.example.com:51820"));
        assert!(problems[0].contains("No such host"));
        assert!(problems[1].contains("bad.conf") && problems[1].contains("2001:db8::1:51820"));
        let msg = plan_error(&problems, false, "C:\\ProgramData\\GridLock\\vpn");
        assert!(msg.starts_with("Kill switch NOT armed."));
        assert!(msg.contains("2 VPN endpoints") && msg.contains("vpn.example.com:51820"));
        // A hostname answer with no addresses is just as unusable.
        let empty = vec![host_lookup("e.conf", "x.example:1", Outcome::Addrs(vec![]))];
        assert!(plan(&empty, None, &[]).is_err());
    }

    #[test]
    fn rearm_falls_back_to_snapshot_and_says_so() {
        let mut snap = Snapshot::new();
        snap.insert("vpn.example.com:51820".into(), vec![sa("1.2.3.4:51820"), sa("[2001:db8::9]:51820")]);
        let lookups = vec![host_lookup(
            "home.conf",
            "vpn.example.com:51820",
            Outcome::Unresolved("timed out".into()),
        )];
        let p = plan(&lookups, Some(&snap), &[]).expect("snapshot covers it");
        assert_eq!(p.snapshot_used, vec!["vpn.example.com:51820"]);
        assert_eq!(p.hosts[0].source, Source::Snapshot);
        assert!(p.warning.as_deref().unwrap().contains("last-known"));
        let eps = endpoint_filters(&p);
        assert!(eps.contains(&(Layer::V4, sa("1.2.3.4:51820"))));
        assert!(eps.contains(&(Layer::V6, sa("[2001:db8::9]:51820"))));
        // The snapshot carries forward for the next re-arm.
        assert_eq!(p.snapshot, snap);

        // An endpoint the snapshot never saw (imported while armed) is refused.
        let new = vec![host_lookup("new.conf", "other.example:51820", Outcome::Unresolved("timed out".into()))];
        let problems = plan(&new, Some(&snap), &[]).unwrap_err();
        assert!(problems[0].contains("other.example:51820") && problems[0].contains("no last-known"));
        assert!(plan_error(&problems, true, "dir").starts_with("Kill switch not updated"));
    }

    #[test]
    fn fresh_answers_replace_the_snapshot() {
        let mut snap = Snapshot::new();
        snap.insert("vpn.example.com:51820".into(), vec![sa("1.1.1.1:51820")]);
        let lookups = vec![host_lookup("home.conf", "vpn.example.com:51820", Outcome::Addrs(vec![sa("2.2.2.2:51820")]))];
        let p = plan(&lookups, Some(&snap), &[]).unwrap();
        assert_eq!(p.endpoints, vec![sa("2.2.2.2:51820")]);
        assert!(p.snapshot_used.is_empty());
        assert_eq!(p.snapshot["vpn.example.com:51820"], vec![sa("2.2.2.2:51820")]);
    }

    #[test]
    fn plan_dedups_and_warns_when_no_endpoint() {
        let lookups = vec![literal_lookup("a.conf", "1.2.3.4:51820"), literal_lookup("b.conf", "1.2.3.4:51820")];
        let p = plan(&lookups, None, &[]).unwrap();
        assert_eq!(endpoint_filters(&p), vec![(Layer::V4, sa("1.2.3.4:51820"))]);
        assert_eq!(p.hosts.len(), 1);

        let p = plan(&[], None, &[]).unwrap();
        assert!(p.endpoints.is_empty());
        assert!(p.warning.as_deref().unwrap().contains("No VPN endpoint"));
        assert!(p.filters.contains(&FilterSpec { layer: Layer::V4, rule: Rule::BlockAll }));
        assert!(p.filters.contains(&FilterSpec { layer: Layer::V6, rule: Rule::BlockAll }));
    }

    // ── condition value encoding ──

    #[test]
    fn address_condition_byte_order() {
        assert_eq!(
            v6_bytes(&"2001:db8::1".parse().unwrap()),
            [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01]
        );
        assert_eq!(
            v6_bytes(&"fe80::aabb:ccdd".parse().unwrap()),
            [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xaa, 0xbb, 0xcc, 0xdd]
        );
        assert_eq!(v4_value(&Ipv4Addr::new(1, 2, 3, 4)), 0x0102_0304);
        assert_eq!(dhcp_port(Layer::V4), 67);
        assert_eq!(dhcp_port(Layer::V6), 547);
    }
}
