//! Windows settings bound to one game (its `.exe`), for the Game Profiles
//! page. Both live in the current user's registry, with the program's full
//! path as the value name, exactly where Windows' own dialogs write them:
//!
//! * the graphics card the game runs on (`DirectX\UserGpuPreferences`,
//!   Settings → Display → Graphics), handled by [`crate::nvcpl::set_gpu_pref`];
//! * fullscreen optimizations off for that game (`AppCompatFlags\Layers`,
//!   the Compatibility tab's "Disable fullscreen optimizations").
//!
//! Pure string logic plus the normal tweak engine, so it compiles and is
//! tested on every system.

use crate::Platform;
use crate::evidence::Level;
use crate::nvcpl::valid_exe_path;
use gridlock_core::protocol::Response;
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};

pub const LAYERS: &str = "HKCU\\Software\\Microsoft\\Windows NT\\CurrentVersion\\AppCompatFlags\\Layers";
/// The compatibility flag behind "Disable fullscreen optimizations".
pub const FSO_OFF: &str = "DISABLEDXMAXIMIZEDWINDOWEDMODE";

/// What is known about each per-game setting: (id, label, level, finding, source).
pub const SETTINGS: &[(&str, &str, Level, &str, &str)] = &[
    (
        "fso",
        "Fullscreen optimizations",
        Level::Fix,
        "Microsoft measured fullscreen optimizations at equal or better performance for almost all games, so leave them on. Turning them off for one game is Microsoft's own advice when that game stutters or lags with them.",
        "Microsoft DirectX blog, Demystifying Fullscreen Optimizations",
    ),
    (
        "gpu",
        "Graphics card for this game",
        Level::Situational,
        "Only matters on a PC with two graphics chips, like most gaming laptops: it makes sure the game runs on the fast one. With one graphics card it changes nothing.",
        "Microsoft, Windows graphics settings",
    ),
];

/// A compatibility-layers value with one flag added or removed. The other
/// flags stay as they are. `None` = no flags left, the value is deleted.
pub fn layers_with(current: Option<&str>, flag: &str, on: bool) -> Option<String> {
    let mut flags: Vec<&str> = current.unwrap_or("").split_whitespace().filter(|f| *f != "~" && !f.eq_ignore_ascii_case(flag)).collect();
    if on {
        flags.push(flag);
    }
    (!flags.is_empty()).then(|| format!("~ {}", flags.join(" ")))
}

pub fn has_flag(current: Option<&str>, flag: &str) -> bool {
    current.unwrap_or("").split_whitespace().any(|f| f.eq_ignore_ascii_case(flag))
}

fn text(v: Option<Value>) -> Option<String> {
    match v {
        Some(Value::Text(s)) => Some(s),
        _ => None,
    }
}

fn hash(path: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_ascii_lowercase().bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

struct ExeFso {
    meta: TweakMeta,
    path: String,
    off: bool,
}

impl Tweak for ExeFso {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let target = Target::Registry { key: LAYERS.into(), name: self.path.clone() };
        let current = match io.read(&target).map_err(Refusal::Unknown)? {
            Some(Value::Text(s)) => Some(s),
            None => None,
            Some(_) => return Err(Refusal::Unknown(format!("{target} is not a text value"))),
        };
        Ok(vec![(target, layers_with(current.as_deref(), FSO_OFF, self.off).map(Value::Text))])
    }
}

/// Turn fullscreen optimizations off (or back to default) for one program.
/// A normal engine change: the original is kept under `win.fso.<hash>` and
/// can be put back from Restore Points.
pub fn set_fso(p: &Platform, path: &str, off: bool) -> Response {
    let path = path.trim().to_string();
    if !valid_exe_path(&path) {
        return Response::err("Enter the full path to an .exe (like C:\\Games\\game.exe).");
    }
    if !cfg!(windows) && !p.is_simulated() {
        return Response::err("Fullscreen optimizations are a Windows setting.");
    }
    let file = path.rsplit('\\').next().unwrap_or(&path).to_string();
    let what = if off { "off" } else { "Windows default" };
    let t = ExeFso {
        meta: TweakMeta::new(format!("win.fso.{:016x}", hash(&path)), format!("Fullscreen optimizations: {file} → {what}"), &path)
            .category(Category::Gpu)
            .tier(Tier::Safe)
            .privilege(Privilege::User)
            .persistence(Persistence::Persistent),
        path,
        off,
    };
    match t.apply(p.io(), &p.user_store()) {
        Ok(r) if r.already_applied => Response::ok(format!("{file} already has fullscreen optimizations {what}"), serde_json::Value::Null),
        Ok(_) => {
            Response::ok(format!("Fullscreen optimizations for {file}: {what}. Reversible from Restore Points"), serde_json::Value::Null)
        }
        Err(e) => Response::err(e.to_string()),
    }
}

/// How one program is set now: `{ ok, fso_off, gpu }` (`gpu`: "2" high
/// performance, "1" power saving, "" not set).
pub fn state(p: &Platform, path: &str) -> serde_json::Value {
    let path = path.trim();
    if !valid_exe_path(path) {
        return serde_json::json!({ "ok": false });
    }
    let read = |key: &str| text(p.io().read(&Target::Registry { key: key.into(), name: path.to_string() }).ok().flatten());
    let gpu = read(crate::wincat::DX_PREFS)
        .and_then(|v| v.split(';').find_map(|part| part.trim().strip_prefix("GpuPreference=").map(str::to_string)))
        .filter(|v| v != "0")
        .unwrap_or_default();
    serde_json::json!({ "ok": true, "path": path, "fso_off": has_flag(read(LAYERS).as_deref(), FSO_OFF), "gpu": gpu })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_flag_changes_and_the_others_stay() {
        assert_eq!(layers_with(None, FSO_OFF, true).as_deref(), Some("~ DISABLEDXMAXIMIZEDWINDOWEDMODE"));
        assert_eq!(layers_with(Some("~ HIGHDPIAWARE"), FSO_OFF, true).as_deref(), Some("~ HIGHDPIAWARE DISABLEDXMAXIMIZEDWINDOWEDMODE"));
        assert_eq!(layers_with(Some("~ DISABLEDXMAXIMIZEDWINDOWEDMODE HIGHDPIAWARE"), FSO_OFF, false).as_deref(), Some("~ HIGHDPIAWARE"));
        assert_eq!(layers_with(Some("~ DISABLEDXMAXIMIZEDWINDOWEDMODE"), FSO_OFF, false), None);
        assert_eq!(
            layers_with(Some("~ disabledxmaximizedwindowedmode"), FSO_OFF, true).as_deref(),
            Some("~ DISABLEDXMAXIMIZEDWINDOWEDMODE")
        );
        assert_eq!(layers_with(None, FSO_OFF, false), None);
        // RUNASADMIN set by the user is kept, never added.
        assert_eq!(layers_with(Some("~ RUNASADMIN"), FSO_OFF, true).as_deref(), Some("~ RUNASADMIN DISABLEDXMAXIMIZEDWINDOWEDMODE"));
        assert!(has_flag(Some("~ HIGHDPIAWARE DISABLEDXMAXIMIZEDWINDOWEDMODE"), FSO_OFF) && !has_flag(Some("~ HIGHDPIAWARE"), FSO_OFF));
    }

    #[test]
    fn the_key_passes_the_registry_policy() {
        assert!(crate::winreg_policy::check(LAYERS, "C:\\Games\\game.exe").is_ok());
        assert!(crate::winreg_policy::check(crate::wincat::DX_PREFS, "C:\\Games\\game.exe").is_ok());
    }

    #[test]
    fn bad_paths_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        for bad in ["", "game.exe", "C:\\Games\\..\\x.exe", "C:\\Games\\game.dll", "\\\\server\\share\\game.exe"] {
            assert!(!set_fso(&p, bad, true).ok, "{bad}");
            assert_eq!(state(&p, bad)["ok"], false, "{bad}");
        }
    }

    // The registry only exists on Windows (real or under Wine).
    #[cfg(windows)]
    #[test]
    fn switch_on_read_back_and_restore() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let exe = "C:\\GridLockTest\\profile-test.exe";
        let before = state(&p, exe);
        assert_eq!(before["fso_off"], false);
        let r = set_fso(&p, exe, true);
        assert!(r.ok, "{}", r.message);
        assert_eq!(state(&p, exe)["fso_off"], true);
        assert!(set_fso(&p, exe, true).message.contains("already"));
        let r = set_fso(&p, exe, false);
        assert!(r.ok, "{}", r.message);
        assert_eq!(state(&p, exe)["fso_off"], false);
    }
}
