//! The kill-switch plan, independent of the firewall that enforces it
//! (nftables on Linux, WFP on Windows).
//!
//! Same policy as the legacy WFP switch: outbound traffic is blocked except
//! loopback, the tunnel interface, UDP to the VPN endpoint(s) and DHCP. DNS is
//! not special-cased, so plain-text DNS can't leak around the tunnel.
//!
//! **Resolve before block**: host-name endpoints are resolved while the
//! network is still open; one that can't be resolved stops the arm. The plan
//! is never produced without the permit the VPN itself needs.

use crate::vpn::{Endpoint, ParsedConfig, tunnel_name};
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillSwitchPlan {
    /// The tunnel interface whose traffic is permitted.
    pub tunnel: String,
    /// UDP destinations of the encrypted outer tunnel.
    pub endpoints: BTreeSet<SocketAddr>,
    pub allow_dhcp: bool,
}

/// Build the plan. `resolve` turns a host name into addresses (injected so
/// tests and dry runs never touch DNS).
pub fn plan(
    tunnel: &str,
    configs: &[ParsedConfig],
    resolve: impl Fn(&str, u16) -> Result<Vec<IpAddr>, String>,
) -> Result<KillSwitchPlan, String> {
    let name = tunnel_name(tunnel).filter(|n| n == tunnel).ok_or_else(|| format!("invalid tunnel name {tunnel:?}"))?;
    let mut endpoints = BTreeSet::new();
    let mut problems = Vec::new();
    for c in configs {
        for e in &c.endpoints {
            match e {
                Endpoint::Addr(sa) => {
                    endpoints.insert(*sa);
                }
                Endpoint::Host { host, port } => match resolve(host, *port) {
                    Ok(ips) if !ips.is_empty() => endpoints.extend(ips.into_iter().map(|ip| SocketAddr::new(ip, *port))),
                    Ok(_) => problems.push(format!("{host} resolved to no address")),
                    Err(e) => problems.push(format!("{host}: {e}")),
                },
            }
        }
    }
    if !problems.is_empty() {
        return Err(format!("kill switch not armed — couldn't resolve: {}", problems.join("; ")));
    }
    if endpoints.is_empty() {
        return Err("kill switch not armed — no VPN endpoint found, so the tunnel itself would be blocked".into());
    }
    Ok(KillSwitchPlan { tunnel: name, endpoints, allow_dhcp: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vpn::tests::conf;
    use crate::vpn::validate_config;

    #[test]
    fn resolves_hosts_and_keeps_ips() {
        let a = validate_config(&conf("", "1.2.3.4:51820")).unwrap();
        let b = validate_config(&conf("", "vpn.example.com:443")).unwrap();
        let p = plan("wg0", &[a, b], |h, _| {
            assert_eq!(h, "vpn.example.com");
            Ok(vec!["5.6.7.8".parse().unwrap(), "2001:db8::5".parse().unwrap()])
        })
        .unwrap();
        assert_eq!(p.endpoints.len(), 3);
        assert!(p.endpoints.contains(&"[2001:db8::5]:443".parse().unwrap()));
    }

    #[test]
    fn unresolvable_host_refuses_to_arm() {
        let b = validate_config(&conf("", "vpn.example.com:443")).unwrap();
        assert!(plan("wg0", &[b], |_, _| Err("NXDOMAIN".into())).is_err());
    }

    #[test]
    fn no_endpoint_refuses_to_arm() {
        assert!(plan("wg0", &[], |_, _| Ok(vec![])).is_err());
    }

    #[test]
    fn tunnel_name_must_already_be_clean() {
        let a = validate_config(&conf("", "1.2.3.4:51820")).unwrap();
        assert!(plan("wg0; rm -rf /", &[a], |_, _| Ok(vec![])).is_err());
    }
}
