//! Windows route, interface counters and router ping (IP Helper), from the
//! legacy `latency.rs`.

use super::*;

/// Best IPv4 route to `dest`: (interface index, next hop). The next hop is None
/// when the destination is on-link (no gateway in between).
pub(crate) fn route_v4(dest: Ipv4Addr) -> Option<(u32, Option<Ipv4Addr>)> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    let d = u32::from_ne_bytes(dest.octets());
    let mut row = MIB_IPFORWARDROW::default();
    let rc = unsafe { GetBestRoute(d, None, &mut row) };
    if rc != 0 {
        return None;
    }
    let hop = Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes());
    let hop = (row.dwForwardNextHop != 0 && hop != dest).then_some(hop);
    Some((row.dwForwardIfIndex, hop))
}

/// IPv4 default gateway (next hop of the best route to 1.1.1.1), for the
/// Connection card. The test itself uses the route to ITS address.
pub(crate) fn default_gateway() -> Option<Ipv4Addr> {
    route_v4(Ipv4Addr::new(1, 1, 1, 1)).and_then(|(_, hop)| hop)
}

fn if_row(index: u32) -> Option<windows::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2> {
    use windows::Win32::NetworkManagement::IpHelper::{GetIfEntry2, MIB_IF_ROW2};
    let mut row = MIB_IF_ROW2 { InterfaceIndex: index, ..Default::default() };
    (unsafe { GetIfEntry2(&mut row) }.0 == 0).then_some(row)
}

/// (InOctets, OutOctets) of interface `index` — all traffic on that adapter.
pub(crate) fn if_octets(index: u32) -> Option<(u64, u64)> {
    if_row(index).map(|r| (r.InOctets, r.OutOctets))
}

pub(crate) fn wstr(buf: &[u16]) -> String {
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    clip(&String::from_utf16_lossy(&buf[..n]))
}

pub(crate) fn path_info(if_index: u32) -> PathInfo {
    let Some(row) = if_row(if_index) else {
        return PathInfo { if_index: Some(if_index), ..Default::default() };
    };
    let alias = wstr(&row.Alias);
    let desc = wstr(&row.Description);
    let medium = medium_for(row.Type);
    let band = if medium == "wifi" {
        netsh_wlan().map(|t| parse_netsh_wlan(&t)).and_then(|v| {
            let connected: Vec<WlanIface> = v.into_iter().filter(|w| w.connected).collect();
            connected
                .iter()
                // Only the WLAN interface that IS this adapter: with two
                // connected radios, the first one may not be the tested path.
                .find(|w| w.description == desc || w.name == alias)
                .and_then(|w| w.band.clone())
        })
    } else {
        None
    };
    PathInfo {
        if_index: Some(if_index),
        vpn: is_vpn_like(row.Type, &desc, &alias),
        adapter: Some(alias).filter(|s| !s.is_empty()),
        adapter_desc: Some(desc).filter(|s| !s.is_empty()),
        medium: Some(medium),
        band,
    }
}

pub(crate) fn icmp_probe(gw: Ipv4Addr) -> ProbeFn {
    use windows::Win32::NetworkManagement::IpHelper::{ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho};
    /// IP_REQ_TIMED_OUT (ipexport.h).
    const IP_REQ_TIMED_OUT: u32 = 11010;
    Arc::new(move || {
        let Ok(handle) = (unsafe { IcmpCreateFile() }) else { return Probe::Error };
        let dest = u32::from_ne_bytes(gw.octets());
        let payload = [0x47u8; 32];
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 64];
        let start = Instant::now();
        let n = unsafe {
            IcmpSendEcho(
                handle,
                dest,
                payload.as_ptr() as *const _,
                payload.len() as u16,
                None,
                reply.as_mut_ptr() as *mut _,
                reply.len() as u32,
                PROBE_TIMEOUT.as_millis() as u32,
            )
        };
        let elapsed = start.elapsed();
        let _ = unsafe { IcmpCloseHandle(handle) };
        if n == 0 {
            // IcmpSendEcho reports why it got no reply through GetLastError.
            let code = unsafe { windows::Win32::Foundation::GetLastError() }.0;
            return classify_failure(code == IP_REQ_TIMED_OUT, elapsed);
        }
        let r = unsafe { std::ptr::read_unaligned(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
        match r.Status {
            // Timed here rather than from RoundTripTime, which is whole ms only.
            0 => Probe::Ok(elapsed.as_secs_f64() * 1000.0),
            IP_REQ_TIMED_OUT => classify_failure(true, elapsed),
            _ => Probe::Error,
        }
    })
}
pub(crate) fn netsh_wlan() -> Option<String> {
    let out = crate::windows::sys_command("netsh.exe").args(["wlan", "show", "interfaces"]).output().ok()?;
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.truncate(64 * 1024);
    Some(s)
}
