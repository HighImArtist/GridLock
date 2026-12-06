//! Read-only package queries for the DeBloater: what is installed (apt,
//! snap, Flatpak) and whether an apt removal would take anything else with it.

use crate::debloat::Kind;
use crate::linux::actions::tool_out;
use std::collections::HashSet;

#[derive(Default)]
pub struct Installed {
    apt: HashSet<String>,
    snap: HashSet<String>,
    flatpak: HashSet<String>,
}

impl Installed {
    pub fn has(&self, k: Kind, id: &str) -> bool {
        match k {
            Kind::Apt => self.apt.contains(id),
            Kind::Snap => self.snap.contains(id),
            Kind::Flatpak => self.flatpak.contains(id),
            Kind::Appx => false,
        }
    }
}

/// `dpkg-query -W -f '${Package} ${db:Status-Abbrev}\n'` lines → installed names.
pub fn parse_dpkg(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let name = it.next()?;
            let st = it.next()?;
            st.starts_with("ii").then(|| name.split(':').next().unwrap_or(name).to_string())
        })
        .collect()
}

/// `snap list` → names (first column, header skipped).
pub fn parse_snap(text: &str) -> HashSet<String> {
    text.lines().skip(1).filter_map(|l| l.split_whitespace().next().map(str::to_string)).collect()
}

/// `apt-get -s remove X` → names it would remove (`Remv name [ver]`).
pub fn parse_apt_sim(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.strip_prefix("Remv ")).filter_map(|r| r.split_whitespace().next().map(str::to_string)).collect()
}

pub fn installed() -> Installed {
    let apt = tool_out("/usr/bin/dpkg-query", &["-W", "-f", "${Package} ${db:Status-Abbrev}\n"], false)
        .map(|s| parse_dpkg(&s))
        .unwrap_or_default();
    let snap = tool_out("/usr/bin/snap", &["list"], false).map(|s| parse_snap(&s)).unwrap_or_default();
    use crate::linux::actions::{flatpak_as_caller, flatpak_ids};
    let mut flatpak: HashSet<String> = tool_out("/usr/bin/flatpak", &["list", "--app", "--columns=application"], true)
        .map(|s| flatpak_ids(&s).into_iter().collect())
        .unwrap_or_default();
    // As root (the helper) that list has only system-wide apps: add the ones
    // installed for the account that asked.
    if crate::linux::io::is_root()
        && let Ok(own) = flatpak_as_caller(&["list", "--user", "--app", "--columns=application"])
    {
        flatpak.extend(flatpak_ids(&own));
    }
    Installed { apt, snap, flatpak }
}

/// Refuse an apt removal that is essential/required or would remove anything
/// beyond the package itself (a dependency chain into the desktop).
pub fn apt_removal_is_contained(pkg: &str) -> Result<(), String> {
    let meta = tool_out("/usr/bin/dpkg-query", &["-W", "-f", "${Essential} ${Priority}", pkg], false)
        .map_err(|e| format!("can't read {pkg}'s package data: {e}"))?;
    let m = meta.to_ascii_lowercase();
    if m.contains("yes") || m.contains("required") || m.contains("important") {
        return Err(format!("{pkg} is an essential/required package; GridLock never removes it"));
    }
    let sim = tool_out("/usr/bin/apt-get", &["-s", "remove", pkg], false).map_err(|e| format!("apt couldn't plan the removal: {e}"))?;
    let gone = parse_apt_sim(&sim);
    let extra: Vec<&String> = gone.iter().filter(|g| g.as_str() != pkg).collect();
    if !gone.iter().any(|g| g == pkg) {
        return Err(format!("{pkg} is not installed"));
    }
    if !extra.is_empty() {
        return Err(format!(
            "removing {pkg} would also remove {} — GridLock only removes a package on its own",
            extra.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        let d = parse_dpkg("kpat ii \nfoo rc \nlibc6:amd64 ii \n");
        assert!(d.contains("kpat") && d.contains("libc6") && !d.contains("foo"));
        let s = parse_snap("Name Version Rev Tracking Publisher Notes\nfirefox 1 2 latest/stable mozilla -\ncore22 x y z canonical base\n");
        assert!(s.contains("firefox") && s.contains("core22"));
        let a = parse_apt_sim("Reading package lists...\nRemv kpat [4:24.12]\nRemv kpat-data [4:24.12]\n");
        assert_eq!(a, vec!["kpat", "kpat-data"]);
    }
}
