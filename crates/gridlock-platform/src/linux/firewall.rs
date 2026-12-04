//! GridLock's nftables rulesets. Each lives in its own `inet gridlock_*`
//! table, so loading or deleting it never touches anyone else's rules
//! (ufw, firewalld, Docker, libvirt, wg-quick all keep theirs).

use gridlock_core::killswitch::KillSwitchPlan;
use std::net::SocketAddr;

pub const INBOUND_TABLE: &str = "gridlock_inbound";
pub const KILLSWITCH_TABLE: &str = "gridlock_killswitch";

/// Drop unsolicited inbound traffic. Replies, loopback, the ICMP that keeps
/// TCP/IPv6 working, and DHCP replies pass.
pub fn inbound_ruleset() -> String {
    format!(
        "table inet {INBOUND_TABLE} {{
  chain input {{
    type filter hook input priority filter; policy drop;
    ct state established,related accept
    ct state invalid drop
    iifname \"lo\" accept
    icmp type {{ destination-unreachable, time-exceeded, parameter-problem }} accept
    icmpv6 type {{ destination-unreachable, packet-too-big, time-exceeded, parameter-problem, nd-router-advert, nd-neighbor-solicit, nd-neighbor-advert }} accept
    udp sport 67 udp dport 68 accept
    udp sport 547 udp dport 546 accept
  }}
}}
"
    )
}

fn endpoint_rule(sa: &SocketAddr) -> String {
    match sa {
        SocketAddr::V4(a) => format!("    ip daddr {} udp dport {} accept\n", a.ip(), a.port()),
        SocketAddr::V6(a) => format!("    ip6 daddr {} udp dport {} accept\n", a.ip(), a.port()),
    }
}

/// The kill switch: everything outbound is dropped except loopback, the
/// tunnel interface, UDP to the VPN endpoint(s), DHCP and IPv6 neighbour
/// discovery. Same policy as the legacy WFP filters. Traffic this PC
/// forwards (VMs, containers, a hotspot) may only leave through the tunnel
/// too, and only replies come back in from it.
pub fn killswitch_ruleset(p: &KillSwitchPlan) -> String {
    let mut s = format!(
        "table inet {KILLSWITCH_TABLE} {{\n  chain output {{\n    type filter hook output priority filter; policy drop;\n    oifname \"lo\" accept\n    oifname \"{}\" accept\n",
        p.tunnel
    );
    for e in &p.endpoints {
        s.push_str(&endpoint_rule(e));
    }
    if p.allow_dhcp {
        s.push_str("    udp sport 68 udp dport 67 accept\n    udp sport 546 udp dport 547 accept\n");
    }
    s.push_str("    icmpv6 type { nd-router-solicit, nd-neighbor-solicit, nd-neighbor-advert } accept\n");
    s.push_str("    reject with icmpx type admin-prohibited\n  }\n");
    s.push_str(&format!(
        "  chain forward {{\n    type filter hook forward priority filter; policy drop;\n    oifname \"{t}\" accept\n    iifname \"{t}\" ct state established,related accept\n  }}\n}}\n",
        t = p.tunnel
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn killswitch_permits_only_what_the_tunnel_needs() {
        let p = KillSwitchPlan {
            tunnel: "wg0".into(),
            endpoints: BTreeSet::from(["1.2.3.4:51820".parse().unwrap(), "[2001:db8::5]:443".parse().unwrap()]),
            allow_dhcp: true,
        };
        let r = killswitch_ruleset(&p);
        assert!(r.contains("policy drop;"));
        assert!(r.contains("oifname \"wg0\" accept"));
        assert!(r.contains("ip daddr 1.2.3.4 udp dport 51820 accept"));
        assert!(r.contains("ip6 daddr 2001:db8::5 udp dport 443 accept"));
        // No blanket DNS permit.
        assert!(!r.contains("dport 53"));
        // Finding 6: forwarded traffic is filtered too, tunnel only.
        let fwd = &r[r.find("chain forward").unwrap()..];
        assert!(fwd.contains("hook forward priority filter; policy drop;"));
        assert!(fwd.contains("oifname \"wg0\" accept"));
        assert!(fwd.contains("iifname \"wg0\" ct state established,related accept"));
        assert_eq!(fwd.matches("accept").count(), 2);
        assert_eq!(r.matches("accept").count(), 9);
        assert!(crate::linux::allow::nft_table_text_ok("inet", "gridlock_killswitch", &r));
    }

    #[test]
    fn inbound_is_its_own_table_with_drop_policy() {
        let r = inbound_ruleset();
        assert!(r.starts_with("table inet gridlock_inbound {"));
        assert!(r.contains("hook input priority filter; policy drop;"));
        assert!(r.contains("ct state established,related accept"));
    }
}
