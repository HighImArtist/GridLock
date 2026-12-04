//! Game server detection: which servers is each app sending UDP to right
//! now? (legacy `gamedetect.rs`) For the game-path A/B test.
//!
//! Windows: games talk to their match server over UDP, which the connection
//! tables don't record, so GridLock listens for 8 s to the
//! Microsoft-Windows-Kernel-Network ETW provider (the source Resource Monitor
//! uses) and totals the UDP datagrams each process SENDS, per remote address
//! and port. That needs administrator rights (a real-time ETW session); GridLock
//! itself runs without them, so the page asks for an elevated GridLock.
//!
//! Linux: no per-socket UDP counters exist without root, so GridLock lists the
//! user's *connected* UDP sockets (/proc/net/udp + /proc/<pid>/fd) that stay
//! open over the same 8 s window. No rates; a game using unconnected sockets
//! won't show. Nothing is captured beyond addresses and ports on either OS.

use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::{LazyLock, Mutex, atomic::AtomicU64};
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
/// Microsoft-Windows-Kernel-Network {7DD42A49-5329-4832-8DFD-43D979153A88}.
const KERNEL_NETWORK: windows::core::GUID = windows::core::GUID::from_u128(0x7dd42a49_5329_4832_8dfd_43d979153a88);
#[cfg(windows)]
/// UDP datagram sent: IPv4 / IPv6 (that provider's event IDs).
const UDP_SEND_V4: u16 = 42;
#[cfg(windows)]
const UDP_SEND_V6: u16 = 58;
#[cfg(windows)]
const SESSION: &str = "GridLock-GamePath-Detect";
pub const LISTEN: Duration = Duration::from_secs(8);
/// A flow needs at least this many datagrams a second to be listed: game
/// traffic is a steady stream, one-off lookups aren't.
const MIN_PPS: f64 = 2.0;
const MAX_CANDIDATES: usize = 10;

/// Well-known UDP services that are never a game server.
const NOT_GAME_PORTS: &[u16] = &[53, 67, 68, 123, 137, 138, 1900, 3702, 5353, 5355];

static DETECTING: AtomicBool = AtomicBool::new(false);

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Flow {
    pub packets: u64,
    pub bytes: u64,
}

/// (pid, remote address, remote port) → totals.
pub type Flows = HashMap<(u32, IpAddr, u16), Flow>;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Candidate {
    pub pid: u32,
    pub process: Option<String>,
    pub ip: String,
    pub port: u16,
    /// None where the OS offers no per-socket counters (Linux).
    pub packets_per_s: Option<f64>,
    pub kbps: Option<f64>,
    /// A private / link-local address: a LAN server, not an internet one.
    pub private: bool,
}

#[allow(dead_code)]
/// IPv4 address property as stored by the provider (network byte order).
pub fn decode_v4(b: &[u8]) -> Option<IpAddr> {
    let a: [u8; 4] = b.try_into().ok()?;
    Some(IpAddr::V4(Ipv4Addr::from(a)))
}

pub fn decode_v6(b: &[u8]) -> Option<IpAddr> {
    let a: [u8; 16] = b.try_into().ok()?;
    Some(IpAddr::V6(Ipv6Addr::from(a)))
}

/// Port property: network byte order.
pub fn decode_port(b: &[u8]) -> Option<u16> {
    let a: [u8; 2] = b.try_into().ok()?;
    Some(u16::from_be_bytes(a))
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.octets()[0] == 100 && (v.octets()[1] & 0xc0) == 64,
        IpAddr::V6(v) => (v.segments()[0] & 0xfe00) == 0xfc00 || (v.segments()[0] & 0xffc0) == 0xfe80,
    }
}

fn never_a_server(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_unspecified() || v.is_loopback() || v.is_multicast() || v.is_broadcast() || v.octets()[3] == 255,
        IpAddr::V6(v) => v.is_unspecified() || v.is_loopback() || v.is_multicast(),
    }
}

/// Turn raw totals into the list the user picks from: steady streams to a real
/// remote address, busiest first, with this PC's own PID left out.
pub fn rank(flows: &Flows, secs: f64, names: &HashMap<u32, String>, own_pid: u32) -> Vec<Candidate> {
    let secs = secs.max(0.001);
    let mut v: Vec<Candidate> = flows
        .iter()
        .filter(|((pid, ip, port), _)| *pid != own_pid && *pid != 0 && !never_a_server(*ip) && !NOT_GAME_PORTS.contains(port))
        .map(|((pid, ip, port), f)| Candidate {
            pid: *pid,
            process: names.get(pid).cloned(),
            ip: ip.to_string(),
            port: *port,
            packets_per_s: Some(f.packets as f64 / secs),
            kbps: Some(f.bytes as f64 * 8.0 / secs / 1000.0),
            private: is_private(*ip),
        })
        .filter(|c| c.packets_per_s.unwrap_or(0.0) >= MIN_PPS)
        .collect();
    v.sort_by(|a, b| b.packets_per_s.unwrap_or(0.0).total_cmp(&a.packets_per_s.unwrap_or(0.0)).then_with(|| a.ip.cmp(&b.ip)));
    v.truncate(MAX_CANDIDATES);
    v
}

fn process_names() -> HashMap<u32, String> {
    let Ok(mut sys) = sysinfo::System::new() else { return HashMap::new() };
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys.processes().iter().map(|(pid, p)| (pid.as_u32(), p.name().to_string_lossy().into_owned())).collect()
}

/// Listen for ~8 s and list the steady streams, busiest first, with the
/// process that sends each. Run it while a match is going.
pub fn detect(p: &crate::Platform) -> Value {
    if p.is_simulated() {
        return json!({ "ok": true, "seconds": 0, "events": 1, "candidates": [
            { "pid": 4242, "process": "game", "ip": "203.0.113.7", "port": 3074, "packets_per_s": 60.0, "kbps": 57.6, "private": false } ] });
    }
    #[cfg(windows)]
    if !crate::windows::compat::is_elevated() {
        return json!({ "ok": false, "needs_admin": true, "error": "Finding the game server needs administrator rights (it reads Windows' network events). Start GridLock as administrator for this, or look the server up in Resource Monitor → Network." });
    }
    if DETECTING.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "busy": true, "error": "Already listening." });
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            DETECTING.store(false, Ordering::SeqCst);
        }
    }
    let _g = Guard;
    #[cfg(windows)]
    {
        match capture(LISTEN) {
            Ok((flows, seen, secs)) => {
                let list = rank(&flows, secs, &process_names(), std::process::id());
                json!({ "ok": true, "seconds": secs, "events": seen, "candidates": list })
            }
            Err(e) => json!({ "ok": false, "error": e }),
        }
    }
    #[cfg(not(windows))]
    {
        let before = linux::connected();
        std::thread::sleep(LISTEN);
        let after = linux::connected();
        let names = process_names();
        let own = std::process::id();
        let mut list: Vec<Candidate> = after
            .iter()
            .filter(|k| before.contains(k))
            .filter(|(pid, ip, port)| *pid != own && !never_a_server(*ip) && !NOT_GAME_PORTS.contains(port))
            .map(|(pid, ip, port)| Candidate {
                pid: *pid,
                process: names.get(pid).cloned(),
                ip: ip.to_string(),
                port: *port,
                packets_per_s: None,
                kbps: None,
                private: is_private(*ip),
            })
            .collect();
        list.sort_by(|a, b| a.private.cmp(&b.private).then_with(|| a.process.cmp(&b.process)).then_with(|| a.ip.cmp(&b.ip)));
        list.dedup_by(|a, b| a.pid == b.pid && a.ip == b.ip && a.port == b.port);
        list.truncate(MAX_CANDIDATES);
        json!({ "ok": true, "seconds": LISTEN.as_secs(), "events": after.len(), "candidates": list, "rates": false })
    }
}

/// `/proc/net/udp[6]` rows in state ESTABLISHED (a connected socket):
/// (inode, remote address, remote port).
pub fn parse_proc_udp(text: &str, v6: bool) -> Vec<(u64, IpAddr, u16)> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 || f[3] != "01" {
            continue;
        }
        let Some((addr, port)) = f[2].split_once(':') else { continue };
        let Ok(port) = u16::from_str_radix(port, 16) else { continue };
        let ip = if v6 {
            if addr.len() != 32 {
                continue;
            }
            // Four 32-bit words, each in host (little-endian) order.
            let mut b = [0u8; 16];
            let mut ok = true;
            for w in 0..4 {
                match u32::from_str_radix(&addr[w * 8..w * 8 + 8], 16) {
                    Ok(x) => b[w * 4..w * 4 + 4].copy_from_slice(&x.to_le_bytes()),
                    Err(_) => ok = false,
                }
            }
            if !ok {
                continue;
            }
            let v = Ipv6Addr::from(b);
            v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v))
        } else {
            let Ok(x) = u32::from_str_radix(addr, 16) else { continue };
            IpAddr::V4(Ipv4Addr::from(x.to_le_bytes()))
        };
        let Ok(inode) = f[9].parse::<u64>() else { continue };
        if port != 0 && inode != 0 {
            out.push((inode, ip, port));
        }
    }
    out
}

#[cfg(not(windows))]
mod linux {
    use super::*;
    use std::collections::HashSet;

    /// The current user's connected UDP sockets: (pid, remote, port).
    pub fn connected() -> HashSet<(u32, IpAddr, u16)> {
        let mut socks: HashMap<u64, (IpAddr, u16)> = HashMap::new();
        for (f, v6) in [("/proc/net/udp", false), ("/proc/net/udp6", true)] {
            if let Ok(t) = std::fs::read_to_string(f) {
                for (inode, ip, port) in parse_proc_udp(&t, v6) {
                    socks.insert(inode, (ip, port));
                }
            }
        }
        let mut out = HashSet::new();
        if socks.is_empty() {
            return out;
        }
        let Ok(procs) = std::fs::read_dir("/proc") else { return out };
        for e in procs.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            // Other users' fd folders aren't readable; that's fine.
            let Ok(fds) = std::fs::read_dir(e.path().join("fd")) else { continue };
            for fd in fds.flatten() {
                let Ok(l) = std::fs::read_link(fd.path()) else { continue };
                let l = l.to_string_lossy();
                if let Some(inode) = l.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']')).and_then(|s| s.parse::<u64>().ok())
                    && let Some((ip, port)) = socks.get(&inode)
                {
                    out.insert((pid, *ip, *port));
                }
            }
        }
        out
    }
}

// ── Windows ETW session ──────────────────────────────────────

#[cfg(windows)]
struct Sink {
    flows: Mutex<Flows>,
    seen: AtomicU64,
}

#[cfg(windows)]
static SINK: LazyLock<Sink> = LazyLock::new(|| Sink { flows: Mutex::new(HashMap::new()), seen: AtomicU64::new(0) });

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// One named property of the event's payload, via TDH (no hard-coded layout).
#[cfg(windows)]
unsafe fn prop(rec: *const windows::Win32::System::Diagnostics::Etw::EVENT_RECORD, name: &[u16]) -> Option<Vec<u8>> {
    use windows::Win32::System::Diagnostics::Etw::{PROPERTY_DATA_DESCRIPTOR, TdhGetProperty, TdhGetPropertySize};
    let d = [PROPERTY_DATA_DESCRIPTOR { PropertyName: name.as_ptr() as u64, ArrayIndex: u32::MAX, Reserved: 0 }];
    let mut size = 0u32;
    if unsafe { TdhGetPropertySize(rec, None, &d, &mut size) } != 0 || size == 0 || size > 64 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    (unsafe { TdhGetProperty(rec, None, &d, &mut buf) } == 0).then_some(buf)
}

#[cfg(windows)]
unsafe extern "system" fn on_event(rec: *mut windows::Win32::System::Diagnostics::Etw::EVENT_RECORD) {
    let Some(r) = (unsafe { rec.as_ref() }) else { return };
    let id = r.EventHeader.EventDescriptor.Id;
    if r.EventHeader.ProviderId != KERNEL_NETWORK || (id != UDP_SEND_V4 && id != UDP_SEND_V6) {
        return;
    }
    SINK.seen.fetch_add(1, Ordering::Relaxed);
    thread_local! {
        static NAMES: [Vec<u16>; 4] = [wide("PID"), wide("size"), wide("daddr"), wide("dport")];
    }
    let parsed = NAMES.with(|n| unsafe {
        let pid = prop(rec, &n[0]).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)?;
        let size = prop(rec, &n[1]).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)?;
        let addr = prop(rec, &n[2])?;
        let ip = if id == UDP_SEND_V4 { decode_v4(&addr) } else { decode_v6(&addr) }?;
        let port = prop(rec, &n[3]).and_then(|b| decode_port(&b))?;
        Some((pid, size, ip, port))
    });
    if let Some((pid, size, ip, port)) = parsed
        && let Ok(mut f) = SINK.flows.lock()
    {
        let e = f.entry((pid, ip, port)).or_default();
        e.packets += 1;
        e.bytes += size as u64;
    }
}

/// EVENT_TRACE_PROPERTIES followed by room for the session name (8-byte aligned).
#[cfg(windows)]
fn properties() -> Vec<u64> {
    use windows::Win32::System::Diagnostics::Etw::{EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, WNODE_FLAG_TRACED_GUID};
    let base = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total = base + (SESSION.len() + 1) * 2;
    let mut buf = vec![0u64; total.div_ceil(8)];
    let p = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    unsafe {
        (*p).Wnode.BufferSize = total as u32;
        (*p).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        (*p).Wnode.ClientContext = 1; // QPC timestamps
        (*p).Wnode.Guid = windows::core::GUID::from_u128(0x6a1e_3c52_9d4b_4f0e_a7c1_5b2f_8e93_d104);
        (*p).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*p).FlushTimer = 1;
        (*p).BufferSize = 64;
        (*p).LoggerNameOffset = base as u32;
    }
    buf
}

#[cfg(windows)]
fn stop_session() {
    use windows::Win32::System::Diagnostics::Etw::{CONTROLTRACE_HANDLE, ControlTraceW, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES};
    let mut props = properties();
    let name = wide(SESSION);
    let _ = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE { Value: 0 },
            windows::core::PCWSTR(name.as_ptr()),
            props.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES,
            EVENT_TRACE_CONTROL_STOP,
        )
    };
}

/// Listen for `dur` and return the per-flow totals, or why it couldn't.
#[cfg(windows)]
fn capture(dur: Duration) -> Result<(Flows, u64, f64), String> {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, WIN32_ERROR};
    use windows::Win32::System::Diagnostics::Etw::{
        CONTROLTRACE_HANDLE, CloseTrace, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES, EnableTraceEx2,
        OpenTraceW, PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, ProcessTrace, StartTraceW,
    };
    let name = wide(SESSION);
    let start = |props: &mut Vec<u64>, h: &mut CONTROLTRACE_HANDLE| unsafe {
        StartTraceW(h, windows::core::PCWSTR(name.as_ptr()), props.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES)
    };
    let mut props = properties();
    let mut h = CONTROLTRACE_HANDLE::default();
    let mut rc: WIN32_ERROR = start(&mut props, &mut h);
    if rc == ERROR_ALREADY_EXISTS {
        // Left over from an earlier run that didn't finish: replace it.
        stop_session();
        props = properties();
        rc = start(&mut props, &mut h);
    }
    if rc == ERROR_ACCESS_DENIED {
        return Err("Windows refused the network-event session: GridLock needs administrator rights for this.".into());
    }
    if rc.0 != 0 {
        return Err(format!("Windows couldn't start the network-event session (error {}).", rc.0));
    }
    let rc = unsafe { EnableTraceEx2(h, &KERNEL_NETWORK, EVENT_CONTROL_CODE_ENABLE_PROVIDER.0, 4, u64::MAX, 0, 0, None) };
    if rc.0 != 0 {
        stop_session();
        return Err(format!("Windows wouldn't enable its network events (error {}).", rc.0));
    }

    if let Ok(mut f) = SINK.flows.lock() {
        f.clear();
    }
    SINK.seen.store(0, Ordering::Relaxed);
    let mut name_buf = wide(SESSION);
    let mut log = EVENT_TRACE_LOGFILEW { LoggerName: windows::core::PWSTR(name_buf.as_mut_ptr()), ..Default::default() };
    log.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    log.Anonymous2.EventRecordCallback = Some(on_event);
    let th = unsafe { OpenTraceW(&mut log) };
    if th.Value == u64::MAX {
        stop_session();
        return Err("Windows couldn't open the network-event session for reading.".into());
    }
    let started = Instant::now();
    let reader = std::thread::spawn(move || {
        let _ = unsafe { ProcessTrace(&[th], None, None) };
    });
    std::thread::sleep(dur);
    // Stopping the session ends ProcessTrace after it delivers what's buffered.
    stop_session();
    let _ = reader.join();
    let secs = started.elapsed().as_secs_f64();
    let _ = unsafe { CloseTrace(th) };
    drop(name_buf);
    let flows = SINK.flows.lock().map(|f| f.clone()).unwrap_or_default();
    Ok((flows, SINK.seen.load(Ordering::Relaxed), secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_fields_decode_in_network_order() {
        assert_eq!(decode_v4(&[203, 0, 113, 7]), Some("203.0.113.7".parse().unwrap()));
        assert_eq!(decode_v4(&[1, 2, 3]), None);
        let v6: Ipv6Addr = "2001:db8::1".parse().unwrap();
        assert_eq!(decode_v6(&v6.octets()), Some(IpAddr::V6(v6)));
        assert_eq!(decode_port(&[0x0c, 0x02]), Some(3074));
        assert_eq!(decode_port(&[1]), None);
    }

    #[test]
    fn candidates_are_steady_remote_streams_busiest_first() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mut f = Flows::new();
        // An 8 s window: the game sends ~60/s to its server, voice ~50/s,
        // a DNS lookup and a multicast announcement now and then.
        f.insert((100, ip("203.0.113.7"), 3074), Flow { packets: 480, bytes: 480 * 120 });
        f.insert((200, ip("198.51.100.9"), 50003), Flow { packets: 400, bytes: 400 * 160 });
        f.insert((100, ip("1.1.1.1"), 53), Flow { packets: 40, bytes: 40 * 60 });
        f.insert((300, ip("239.255.255.250"), 1900), Flow { packets: 50, bytes: 5000 });
        f.insert((100, ip("192.0.2.33"), 443), Flow { packets: 3, bytes: 900 });
        f.insert((7, ip("192.168.1.40"), 27015), Flow { packets: 200, bytes: 200 * 80 });
        f.insert((42, ip("203.0.113.99"), 9000), Flow { packets: 999, bytes: 1 }); // GridLock itself
        let names: HashMap<u32, String> = [(100, "cod.exe".into()), (200, "Discord.exe".into())].into();
        let c = rank(&f, 8.0, &names, 42);
        assert_eq!(
            c.iter().map(|x| (x.ip.as_str(), x.port)).collect::<Vec<_>>(),
            vec![("203.0.113.7", 3074), ("198.51.100.9", 50003), ("192.168.1.40", 27015)]
        );
        assert_eq!(c[0].process.as_deref(), Some("cod.exe"));
        assert_eq!(c[0].packets_per_s, Some(60.0));
        assert!((c[0].kbps.unwrap() - 57.6).abs() < 1e-9);
        assert!(!c[0].private);
        assert!(c[2].private, "a LAN server is listed but marked");
        assert_eq!(c[2].process, None, "unknown process stays unknown");
    }

    #[test]
    fn proc_net_udp_connected_sockets() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
          5: 0A00A8C0:D431 077100CB:0C02 01 00000000:00000000 00:00000000 00000000  1000        0 4242 2 0 0\n\
          6: 00000000:DA30 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 33993 2 0 0\n";
        let s = parse_proc_udp(t, false);
        assert_eq!(s, vec![(4242, "203.0.113.7".parse().unwrap(), 3074)]);
        let six = "  sl local rem st\n   0: 00000000000000000000000000000000:1F90 B80D0120000000000000000001000000:0C02 01 00000000:00000000 00:00000000 00000000 1000 0 77 2 0 0\n";
        assert_eq!(parse_proc_udp(six, true), vec![(77, "2001:db8::1".parse().unwrap(), 3074)]);
    }
}
