//! Linux route, interface counters, Wi-Fi link and router ping for the
//! latency test: `ip route get`, /sys/class/net, `iw dev … link` and an
//! unprivileged ICMP datagram socket (allowed by `net.ipv4.ping_group_range`
//! on current distributions; without it the router ping is reported missing).

use super::*;
use std::path::Path;

pub(crate) const IP: &str = "/usr/sbin/ip";
pub(crate) const IW: &str = "/usr/sbin/iw";

fn tool(exe: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(exe).args(args).env("LC_ALL", "C").stdin(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `1.1.1.1 via 192.168.1.1 dev enp5s0 src 192.168.1.10 uid 1000` →
/// (device, next hop).
pub fn parse_route_get(out: &str) -> Option<(String, Option<Ipv4Addr>)> {
    let words: Vec<&str> = out.split_whitespace().collect();
    let after = |k: &str| words.iter().position(|w| *w == k).and_then(|i| words.get(i + 1)).copied();
    let dev = after("dev")?;
    if !crate::linux::allow::valid_iface(dev) {
        return None;
    }
    Some((dev.to_string(), after("via").and_then(|g| g.parse().ok())))
}

fn ifindex(dev: &str) -> Option<u32> {
    std::fs::read_to_string(format!("/sys/class/net/{dev}/ifindex")).ok()?.trim().parse().ok()
}

pub(crate) fn iface_name(index: u32) -> Option<String> {
    std::fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .find(|n| ifindex(n) == Some(index))
}

pub(crate) fn route_v4(dest: Ipv4Addr) -> Option<(u32, Option<Ipv4Addr>)> {
    let out = tool(IP, &["-4", "-o", "route", "get", &dest.to_string()])?;
    let (dev, hop) = parse_route_get(&out)?;
    Some((ifindex(&dev)?, hop.filter(|h| *h != dest)))
}

pub(crate) fn if_octets(index: u32) -> Option<(u64, u64)> {
    let dev = iface_name(index)?;
    let read = |f: &str| std::fs::read_to_string(format!("/sys/class/net/{dev}/statistics/{f}")).ok()?.trim().parse::<u64>().ok();
    Some((read("rx_bytes")?, read("tx_bytes")?))
}

/// Tunnels and VPNs by kernel type or well-known names (WireGuard, OpenVPN,
/// Tailscale, ZeroTier, Proton, Nord).
pub fn linux_vpn_like(dev: &str, arphrd: u32) -> bool {
    let n = dev.to_ascii_lowercase();
    arphrd == 65534 // ARPHRD_NONE: tun, wireguard
        || ["tun", "tap", "wg", "tailscale", "zt", "proton", "nordlynx", "ppp", "vpn"].iter().any(|p| n.starts_with(p))
}

pub fn freq_band(mhz: u32) -> Option<&'static str> {
    match mhz {
        2400..=2500 => Some("2.4 GHz"),
        5150..=5925 => Some("5 GHz"),
        5926..=7125 => Some("6 GHz"),
        _ => None,
    }
}

/// `iw dev X link`: connected?, SSID-free facts (frequency, signal, rates).
pub fn parse_iw_link(out: &str) -> Option<WlanIface> {
    if out.trim_start().starts_with("Not connected") {
        return None;
    }
    let field = |k: &str| out.lines().find_map(|l| l.trim().strip_prefix(k)).map(str::trim);
    let freq = field("freq:").and_then(|f| f.split_whitespace().next()).and_then(|f| f.parse::<f64>().ok()).map(|f| f.round() as u32);
    let dbm = field("signal:").and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse::<i32>().ok());
    let rate = |k: &str| field(k).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse::<f64>().ok());
    Some(WlanIface {
        name: String::new(),
        description: String::new(),
        state: "connected".into(),
        connected: true,
        radio_type: field("rx bitrate:").map(|s| {
            if s.contains("EHT") {
                "802.11be".into()
            } else if s.contains("HE-") {
                "802.11ax".into()
            } else if s.contains("VHT") {
                "802.11ac".into()
            } else if s.contains("MCS") {
                "802.11n".into()
            } else {
                "802.11a/b/g".into()
            }
        }),
        band: freq.and_then(freq_band).map(str::to_string),
        channel: None,
        // dBm → the rough percentage Windows shows (−100 dBm = 0 %, −50 = 100 %).
        signal_pct: dbm.map(|d| (2 * (d + 100)).clamp(0, 100) as u32),
        rx_mbps: rate("rx bitrate:"),
        tx_mbps: rate("tx bitrate:"),
    })
}

pub(crate) fn wifi_link(dev: &str) -> Option<WlanIface> {
    if !Path::new(&format!("/sys/class/net/{dev}/wireless")).exists() || !crate::linux::allow::valid_iface(dev) {
        return None;
    }
    let mut w = parse_iw_link(&tool(IW, &["dev", dev, "link"])?)?;
    w.name = dev.to_string();
    Some(w)
}

pub(crate) fn path_info(if_index: u32) -> PathInfo {
    let Some(dev) = iface_name(if_index) else {
        return PathInfo { if_index: Some(if_index), ..Default::default() };
    };
    let arphrd: u32 = std::fs::read_to_string(format!("/sys/class/net/{dev}/type")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let wifi = Path::new(&format!("/sys/class/net/{dev}/wireless")).exists();
    let vpn = linux_vpn_like(&dev, arphrd);
    let medium = if wifi {
        "wifi"
    } else if vpn {
        "tunnel"
    } else if arphrd == 1 {
        "ethernet"
    } else {
        "other"
    };
    let driver = std::fs::read_link(format!("/sys/class/net/{dev}/device/driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()));
    PathInfo {
        if_index: Some(if_index),
        band: if wifi { wifi_link(&dev).and_then(|w| w.band) } else { None },
        adapter: Some(dev),
        adapter_desc: driver,
        medium: Some(medium),
        vpn,
    }
}

static ICMP_SEQ: AtomicU16 = AtomicU16::new(1);

/// One ICMP echo to the router through an unprivileged datagram socket.
pub(crate) fn icmp_probe(gw: Ipv4Addr) -> ProbeFn {
    Arc::new(move || {
        let start = Instant::now();
        let seq = ICMP_SEQ.fetch_add(1, Ordering::Relaxed);
        // SAFETY: plain socket calls on a descriptor this closure owns and
        // closes on every path; buffers are local with their real lengths.
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMP);
            if fd < 0 {
                return Probe::Error;
            }
            let tv = libc::timeval {
                tv_sec: PROBE_TIMEOUT.as_secs() as libc::time_t,
                tv_usec: PROBE_TIMEOUT.subsec_micros() as libc::suseconds_t,
            };
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&tv as *const libc::timeval).cast(),
                std::mem::size_of::<libc::timeval>() as u32,
            );
            let mut addr: libc::sockaddr_in = std::mem::zeroed();
            addr.sin_family = libc::AF_INET as libc::sa_family_t;
            addr.sin_addr.s_addr = u32::from_ne_bytes(gw.octets());
            // Echo request: type 8; the kernel fills the identifier and checksum.
            let mut pkt = [0x47u8; 40];
            pkt[..8].copy_from_slice(&[8, 0, 0, 0, 0, 0, 0, 0]);
            pkt[6..8].copy_from_slice(&seq.to_be_bytes());
            let sent = libc::sendto(
                fd,
                pkt.as_ptr().cast(),
                pkt.len(),
                0,
                (&addr as *const libc::sockaddr_in).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as u32,
            );
            if sent < 0 {
                libc::close(fd);
                return Probe::Error;
            }
            let mut buf = [0u8; 128];
            loop {
                let n = libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0);
                if n < 0 {
                    let e = std::io::Error::last_os_error();
                    libc::close(fd);
                    let timed_out = matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut);
                    return classify_failure(timed_out, start.elapsed());
                }
                // Echo reply (type 0) for this sequence number.
                if n >= 8 && buf[0] == 0 && buf[6..8] == seq.to_be_bytes() {
                    libc::close(fd);
                    return Probe::Ok(start.elapsed().as_secs_f64() * 1000.0);
                }
                if start.elapsed() >= PROBE_TIMEOUT {
                    libc::close(fd);
                    return classify_failure(true, start.elapsed());
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_and_link_parse() {
        let r = parse_route_get("1.1.1.1 via 192.168.1.1 dev enp5s0 src 192.168.1.10 uid 1000 \\    cache");
        assert_eq!(r, Some(("enp5s0".to_string(), Some(Ipv4Addr::new(192, 168, 1, 1)))));
        assert_eq!(parse_route_get("10.0.0.5 dev wg0 src 10.0.0.2 uid 1000"), Some(("wg0".to_string(), None)));
        assert_eq!(parse_route_get("1.1.1.1 dev ../x"), None);
        let link = "Connected to aa:bb:cc:dd:ee:ff (on wlp4s0)\n\tSSID: home\n\tfreq: 5180.0\n\tsignal: -58 dBm\n\trx bitrate: 866.7 MBit/s VHT-MCS 9 80MHz short GI VHT-NSS 2\n\ttx bitrate: 650.0 MBit/s VHT-MCS 7 80MHz VHT-NSS 2\n";
        let w = parse_iw_link(link).unwrap();
        assert_eq!(w.band.as_deref(), Some("5 GHz"));
        assert_eq!(w.signal_pct, Some(84));
        assert_eq!(w.radio_type.as_deref(), Some("802.11ac"));
        assert_eq!(w.rx_mbps, Some(866.7));
        assert!(parse_iw_link("Not connected.").is_none());
        assert!(linux_vpn_like("wg0", 65534) && linux_vpn_like("tailscale0", 1) && !linux_vpn_like("eno1", 1));
        assert_eq!(freq_band(2437), Some("2.4 GHz"));
        assert_eq!(freq_band(6115), Some("6 GHz"));
    }
}
