//! KDE Plasma desktop settings GridLock may change: a short, fixed list of
//! keys in the user's own `~/.config` files, each checked against the
//! settings schema Plasma 6 installs (`/usr/share/config.kcfg`) or the
//! program that reads it.
//!
//! The files are KDE's INI format. An edit changes or removes exactly one
//! `key=value` line; everything else in the file stays byte for byte.

use std::path::{Path, PathBuf};

/// (file, group, key, values GridLock writes).
pub const KEYS: &[(&str, &str, &str, &[&str])] = &[
    // baloo_file reads this at start (libKF6Baloo).
    ("baloofilerc", "Basic Settings", "Indexing-Enabled", &["false"]),
    // landingpage_kdeglobalssettings.kcfg / kwin.kcfg, group KDE.
    ("kdeglobals", "KDE", "AnimationDurationFactor", &["0"]),
    // KWin's effect loader: <effect>Enabled in [Plugins].
    ("kwinrc", "Plugins", "blurEnabled", &["false"]),
    // splashscreensettings.kcfg: theme "None" with engine "none".
    ("ksplashrc", "KSplash", "Engine", &["none"]),
    ("ksplashrc", "KSplash", "Theme", &["None"]),
];

pub fn key_allowed(file: &str, group: &str, key: &str) -> bool {
    KEYS.iter().any(|(f, g, k, _)| *f == file && *g == group && *k == key)
}

pub fn value_allowed(file: &str, group: &str, key: &str, value: &str) -> bool {
    KEYS.iter().any(|(f, g, k, vals)| *f == file && *g == group && *k == key && vals.contains(&value))
}

/// Whether Plasma is installed (the settings mean nothing elsewhere).
pub fn present(root: &Path) -> bool {
    ["usr/bin/plasmashell", "usr/bin/kwin_wayland", "usr/bin/kwin_x11"].iter().any(|p| root.join(p).exists())
}

/// The user's settings folder: `<root>/home/.config` in simulation, else
/// `$XDG_CONFIG_HOME` or `~/.config`.
pub fn config_dir(root: &Path, simulated: bool) -> Result<PathBuf, String> {
    if simulated {
        return Ok(root.join("home/.config"));
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".config")))
        .ok_or_else(|| "no home folder".to_string())
}

/// The key part of a line, without KDE's `[$i]`-style markers.
fn line_key(line: &str) -> Option<(&str, bool)> {
    let (name, _) = line.split_once('=')?;
    let name = name.trim();
    match name.split_once('[') {
        Some((base, _)) => Some((base, true)),
        None => Some((name, false)),
    }
}

/// (first line of the group's body, one past its last line), if the group exists.
fn group_span(lines: &[&str], group: &str) -> Option<(usize, usize)> {
    let header = format!("[{group}]");
    let start = lines.iter().position(|l| l.trim() == header)? + 1;
    let end = lines[start..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |n| start + n);
    Some((start, end))
}

/// The value of `key` in `[group]`. `Err` when the key carries a marker
/// (locked or locale-specific): GridLock leaves those alone.
pub fn ini_get(text: &str, group: &str, key: &str) -> Result<Option<String>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let Some((a, z)) = group_span(&lines, group) else { return Ok(None) };
    for l in &lines[a..z] {
        match line_key(l) {
            Some((k, true)) if k == key => return Err(format!("{key} is locked or marked in this file, so GridLock leaves it alone")),
            Some((k, false)) if k == key => return Ok(l.split_once('=').map(|(_, v)| v.trim().to_string())),
            _ => {}
        }
    }
    Ok(None)
}

/// `text` with `key` in `[group]` set to `value`, or removed for `None`.
pub fn ini_set(text: &str, group: &str, key: &str, value: Option<&str>) -> Result<String, String> {
    ini_get(text, group, key)?; // refuses marked keys
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let span = group_span(&refs, group);
    let found = span.and_then(|(a, z)| (a..z).find(|i| line_key(&lines[*i]).is_some_and(|(k, _)| k == key)));
    match (value, span, found) {
        (Some(v), _, Some(i)) => lines[i] = format!("{key}={v}"),
        (Some(v), Some((a, z)), None) => {
            // After the group's last setting, before trailing blank lines.
            let at = (a..z).rev().find(|i| !lines[*i].trim().is_empty()).map_or(a, |i| i + 1);
            lines.insert(at, format!("{key}={v}"));
        }
        (Some(v), None, _) => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{group}]"));
            lines.push(format!("{key}={v}"));
        }
        (None, _, Some(i)) => {
            lines.remove(i);
        }
        (None, _, None) => return Ok(text.to_string()),
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KWINRC: &str = "[Compositing]\nAllowTearing=true\n\n[Plugins]\nblurEnabled=true\ncontrastEnabled=true\n\n[Tiling][861c][8504]\npadding=4\n\n[Xwayland]\nScale=1\n";

    #[test]
    fn reads_only_the_named_group() {
        assert_eq!(ini_get(KWINRC, "Plugins", "blurEnabled").unwrap().as_deref(), Some("true"));
        assert_eq!(ini_get(KWINRC, "Compositing", "blurEnabled").unwrap(), None);
        assert_eq!(ini_get(KWINRC, "Nope", "x").unwrap(), None);
        assert_eq!(ini_get("", "KDE", "x").unwrap(), None);
        assert!(ini_get("[KDE]\nAnimationDurationFactor[$i]=1\n", "KDE", "AnimationDurationFactor").is_err());
    }

    #[test]
    fn one_line_changes_and_comes_back() {
        let off = ini_set(KWINRC, "Plugins", "blurEnabled", Some("false")).unwrap();
        assert_eq!(off, KWINRC.replace("blurEnabled=true", "blurEnabled=false"));
        assert_eq!(ini_set(&off, "Plugins", "blurEnabled", Some("true")).unwrap(), KWINRC);
        // A new key goes to the end of its group, not into the next one.
        let add = ini_set(KWINRC, "Plugins", "x", Some("1")).unwrap();
        assert!(add.contains("contrastEnabled=true\nx=1\n\n[Tiling][861c][8504]\n"), "{add}");
        assert_eq!(ini_set(&add, "Plugins", "x", None).unwrap(), KWINRC);
        // A new group goes to the end of the file; an empty file gets just it.
        let new = ini_set(KWINRC, "KDE", "AnimationDurationFactor", Some("0")).unwrap();
        assert!(new.ends_with("Scale=1\n\n[KDE]\nAnimationDurationFactor=0\n"), "{new}");
        assert_eq!(ini_set("", "Basic Settings", "Indexing-Enabled", Some("false")).unwrap(), "[Basic Settings]\nIndexing-Enabled=false\n");
        // Removing what is not there changes nothing.
        assert_eq!(ini_set(KWINRC, "Plugins", "nope", None).unwrap(), KWINRC);
        assert!(ini_set("[KDE]\nSingleClick[$i]=false\n", "KDE", "SingleClick", Some("true")).is_err());
    }

    #[test]
    fn only_listed_keys_and_values() {
        assert!(key_allowed("kwinrc", "Plugins", "blurEnabled"));
        assert!(!key_allowed("kwinrc", "Plugins", "kwin4_effect_evilEnabled"));
        assert!(!key_allowed("../x", "Plugins", "blurEnabled"));
        assert!(value_allowed("kwinrc", "Plugins", "blurEnabled", "false"));
        assert!(!value_allowed("kwinrc", "Plugins", "blurEnabled", "true\n[Evil]"));
        for (f, g, k, vals) in KEYS {
            assert!(f.bytes().all(|b| b.is_ascii_alphanumeric()), "{f}");
            assert!(!g.contains(['[', ']', '\n']) && !k.contains(['=', '[', '\n']), "{g} {k}");
            assert!(!vals.is_empty());
        }
    }
}
