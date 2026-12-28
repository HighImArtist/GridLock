//! Heroic Games Launcher: each game has `GamesConfig/<app>.json` with its
//! own switches (`useGameMode`, `showMangohud`) and an environment list
//! (`enviromentOptions`, Heroic's own spelling).

use super::launch::Word;
use super::{Facts, Game, LauncherInfo, OptState, Packaging, Report, Store, is_running, read_small, replace_file};
use crate::Platform;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

const MAX: u64 = 4 * 1024 * 1024;
const MAX_LIBRARY: u64 = 64 * 1024 * 1024;
const ENV: &str = "enviromentOptions";

pub struct Root {
    pub path: PathBuf,
    pub pack: Packaging,
}

pub fn roots(home: &Path) -> Vec<Root> {
    let mut out: Vec<Root> = Vec::new();
    for (rel, pack) in [(".config/heroic", Packaging::Native), (".var/app/com.heroicgameslauncher.hgl/config/heroic", Packaging::Flatpak)] {
        let Ok(path) = fs::canonicalize(home.join(rel)) else { continue };
        if path.join("GamesConfig").is_dir() && !out.iter().any(|r| r.path == path) {
            out.push(Root { path, pack });
        }
    }
    out
}

fn json_file(path: &Path, max: u64) -> Option<Value> {
    serde_json::from_str(&read_small(path, max)?).ok()
}

/// app name → (title, installed) from Heroic's library files.
fn titles(root: &Path) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for (file, list) in [
        ("sideload_apps/library.json", "games"),
        ("store_cache/legendary_library.json", "library"),
        ("store_cache/gog_library.json", "games"),
        ("store_cache/nile_library.json", "library"),
    ] {
        let Some(j) = json_file(&root.join(file), MAX_LIBRARY) else { continue };
        for g in j[list].as_array().map(Vec::as_slice).unwrap_or_default() {
            if let (Some(app), Some(title)) = (g["app_name"].as_str(), g["title"].as_str()) {
                out.push((app.to_string(), title.to_string(), g["is_installed"].as_bool().unwrap_or(true)));
            }
        }
    }
    // Epic's own list of what is installed.
    if let Some(j) = json_file(&root.join("legendaryConfig/legendary/installed.json"), MAX_LIBRARY) {
        for (app, g) in j.as_object().into_iter().flatten() {
            if let Some(title) = g["title"].as_str() {
                out.push((app.clone(), title.to_string(), true));
            }
        }
    }
    out
}

pub struct App {
    pub id: String,
    pub title: String,
    pub file: PathBuf,
    pub settings: Value,
}

/// Installed games that have a settings file.
pub fn apps(root: &Path) -> Vec<App> {
    let known = titles(root);
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(root.join("GamesConfig")) else { return out };
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(id) = name.strip_suffix(".json") else { continue };
        let Some(j) = json_file(&e.path(), MAX) else { continue };
        let settings = &j[id];
        if !settings.is_object() {
            continue;
        }
        let entries: Vec<_> = known.iter().filter(|(a, ..)| a == id).collect();
        // Listed, and every list says it is not installed: skip it.
        if !entries.is_empty() && entries.iter().all(|(_, _, installed)| !installed) {
            continue;
        }
        let title = entries.first().map(|(_, t, _)| t.clone()).unwrap_or_else(|| id.to_string());
        out.push(App { id: id.to_string(), title, file: e.path(), settings: settings.clone() });
    }
    out
}

fn env_has(settings: &Value, k: &str, v: &str) -> bool {
    settings[ENV].as_array().is_some_and(|a| a.iter().any(|e| e["key"] == k && e["value"] == v))
}

/// Whether the option is on in these settings.
pub fn is_on(settings: &Value, opt: &str) -> bool {
    match (opt, super::word(opt)) {
        ("gamemode", _) => settings["useGameMode"] == true,
        ("mangohud", _) => settings["showMangohud"] == true,
        (_, Some(Word::Env(k, v))) => env_has(settings, k, v),
        _ => false,
    }
}

/// The settings key and its new value for this switch.
fn change(settings: &Value, opt: &str, on: bool) -> Option<(&'static str, Value)> {
    match (opt, super::word(opt)) {
        ("gamemode", _) => Some(("useGameMode", json!(on))),
        ("mangohud", _) => Some(("showMangohud", json!(on))),
        (_, Some(Word::Env(k, v))) => {
            let mut list: Vec<Value> = settings[ENV].as_array().cloned().unwrap_or_default();
            list.retain(|e| e["key"] != k);
            if on {
                list.push(json!({ "key": k, "value": v }));
            }
            Some((ENV, Value::Array(list)))
        }
        _ => None,
    }
}

/// The byte span of `key`'s value inside the object that is the value of
/// the top-level key `app`. `Err(pos)` = not there; `pos` is just after that
/// object's `{`.
fn value_span(text: &str, app: &str, key: &str) -> Option<Result<(usize, usize), usize>> {
    let b = text.as_bytes();
    let string_end = |mut i: usize| {
        i += 1;
        while i < b.len() && b[i] != b'"' {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        (i < b.len()).then_some(i + 1)
    };
    let skip_ws = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    // The end of the value starting at `i`.
    let value_end = |mut i: usize| -> Option<usize> {
        match *b.get(i)? {
            b'"' => string_end(i),
            b'{' | b'[' => {
                let mut depth = 0usize;
                loop {
                    match *b.get(i)? {
                        b'"' => {
                            i = string_end(i)?;
                            continue;
                        }
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(i + 1);
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => {
                while i < b.len() && !matches!(b[i], b',' | b'}' | b']') && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                Some(i)
            }
        }
    };
    // Walk the keys of one object whose `{` is at `open`; call back per key.
    let find_key = |open: usize, want: &str| -> Option<Result<(usize, usize), usize>> {
        let mut i = skip_ws(open + 1);
        loop {
            match *b.get(i)? {
                b'}' => return Some(Err(open + 1)),
                b',' => i = skip_ws(i + 1),
                b'"' => {
                    let end = string_end(i)?;
                    let name: String = serde_json::from_str(&text[i..end]).ok()?;
                    i = skip_ws(end);
                    if *b.get(i)? != b':' {
                        return None;
                    }
                    let start = skip_ws(i + 1);
                    let stop = value_end(start)?;
                    if name == want {
                        return Some(Ok((start, stop)));
                    }
                    i = skip_ws(stop);
                }
                _ => return None,
            }
        }
    };
    let top = skip_ws(0);
    if *b.get(top)? != b'{' {
        return None;
    }
    let (start, _) = find_key(top, app)?.ok()?;
    if b[start] != b'{' {
        return None;
    }
    find_key(start, key)
}

/// `text` with `[app][key] = value`, everything else as it was. Falls back
/// to writing the whole file again when the in-place edit can't be proven.
pub fn set_json(text: &str, app: &str, key: &str, value: &Value) -> Result<String, String> {
    let mut want: Value = serde_json::from_str(text).map_err(|e| format!("Heroic's settings file could not be read: {e}"))?;
    if !want[app].is_object() {
        return Err("This game has no settings block in its file.".into());
    }
    want[app][key] = value.clone();
    // Heroic writes two spaces per level; a game's keys sit at level two.
    let pretty = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?.replace('\n', "\n    ");
    let edited = match value_span(text, app, key) {
        Some(Ok((a, z))) => Some(format!("{}{}{}", &text[..a], pretty, &text[z..])),
        Some(Err(at)) => {
            let empty = text[at..].trim_start().starts_with('}');
            let name = serde_json::to_string(key).map_err(|e| e.to_string())?;
            Some(format!("{}\n    {name}: {pretty}{}{}", &text[..at], if empty { "\n  " } else { "," }, &text[at..]))
        }
        None => None,
    };
    match edited {
        Some(e) if serde_json::from_str::<Value>(&e).is_ok_and(|v| v == want) => Ok(e),
        _ => serde_json::to_string_pretty(&want).map_err(|e| e.to_string()),
    }
}

const RUNNING: &str = "Heroic is open. It keeps these settings in memory and can write over a change made from outside: close Heroic first, or use the game's Settings page in Heroic.";

pub fn collect(p: &Platform, home: &Path, f: &Facts, out: &mut Report) {
    let running = is_running(p.root(), &["heroic"]);
    for root in roots(home) {
        let apps = apps(&root.path);
        let name = format!("Heroic{}", root.pack.label());
        out.launchers.push(LauncherInfo {
            name: name.clone(),
            path: root.path.display().to_string(),
            running,
            games: apps.len(),
            note: None,
        });
        for app in apps {
            let wine = app.settings["wineVersion"]["name"].as_str().filter(|n| !n.is_empty());
            let options = super::OPTIONS
                .iter()
                .map(|o| {
                    let on = is_on(&app.settings, o.id);
                    // A switch that is on while its tool is missing does
                    // nothing; say so instead of hiding it.
                    OptState { id: o.id, on, blocked: super::blocked(o.id, Store::Heroic, root.pack, wine.is_some(), f), preview: None }
                })
                .collect();
            out.games.push(Game {
                key: format!("heroic|{}|{}", root.path.display(), app.id),
                title: app.title,
                launcher: name.clone(),
                runner: wine.unwrap_or("Linux version").to_string(),
                launch: None,
                locked: running.then(|| RUNNING.to_string()),
                options,
            });
        }
    }
}

/// `rest` = `<config folder>|<app>`. Returns the game's title.
pub fn set(p: &Platform, home: &Path, f: &Facts, rest: &str, opt: &str, on: bool) -> Result<String, String> {
    let (root_path, id) = rest.rsplit_once('|').ok_or("Unknown game.")?;
    let root = roots(home).into_iter().find(|r| r.path == Path::new(root_path)).ok_or("That Heroic installation is gone.")?;
    let app = apps(&root.path).into_iter().find(|a| a.id == id).ok_or("That game has no settings file any more.")?;
    let wine = app.settings["wineVersion"]["name"].as_str().is_some_and(|n| !n.is_empty());
    if on && let Some(why) = super::blocked(opt, Store::Heroic, root.pack, wine, f) {
        return Err(why);
    }
    let heroic_open = || is_running(p.root(), &["heroic"]);
    if heroic_open() {
        return Err(RUNNING.into());
    }
    if is_on(&app.settings, opt) == on {
        return Ok(app.title);
    }
    let (key, value) = change(&app.settings, opt, on).ok_or("Unknown option.")?;
    let text = read_small(&app.file, MAX).ok_or("Couldn't read the game's settings file.")?;
    let edited = set_json(&text, &app.id, key, &value)?;
    if heroic_open() {
        return Err(RUNNING.into());
    }
    replace_file(&app.file, &edited)?;
    Ok(app.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape Heroic 2.x writes (two-space indent, its own key order).
    const GAME: &str = "{\n  \"Bluejay\": {\n    \"autoInstallDxvk\": true,\n    \"enviromentOptions\": [],\n    \"wrapperOptions\": [],\n    \"useGameMode\": false,\n    \"language\": \"a \\\"quoted\\\" } text\",\n    \"wineVersion\": {\n      \"bin\": \"/x/proton\",\n      \"name\": \"Proton-CachyOS-latest\",\n      \"type\": \"proton\"\n    },\n    \"winePrefix\": \"/home/u/Games/Heroic/Prefixes/default/Bluejay\"\n  },\n  \"version\": \"v0\",\n  \"explicit\": true\n}";

    fn fixture(root: &Path) -> PathBuf {
        let home = root.join("home");
        let cfg = home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic");
        let w = |rel: &str, s: &str| {
            let f = cfg.join(rel);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, s).unwrap();
        };
        w("GamesConfig/Bluejay.json", GAME);
        w("GamesConfig/gone.json", "{\"gone\": {\"useGameMode\": true}, \"version\": \"v0\"}");
        w("GamesConfig/broken.json", "{ not json");
        w(
            "store_cache/legendary_library.json",
            "{\"library\": [{\"app_name\": \"Bluejay\", \"title\": \"Blue Jay Game\", \"is_installed\": true}, {\"app_name\": \"gone\", \"title\": \"Removed Game\", \"is_installed\": false}]}",
        );
        home
    }

    fn facts(gamemode: bool) -> Facts {
        Facts {
            host_gamemode: gamemode,
            host_mangohud: false,
            flatpak_mangohud: true,
            snap_gamemode: false,
            snap_mangohud: false,
            nvidia: true,
            rtx40: true,
            gamemode_missing_group: None,
        }
    }

    #[test]
    fn in_place_edits_change_one_value() {
        let on = set_json(GAME, "Bluejay", "useGameMode", &json!(true)).unwrap();
        assert_eq!(on, GAME.replace("\"useGameMode\": false", "\"useGameMode\": true"));
        // A key Heroic has not written yet goes first in the game's block.
        let hud = set_json(GAME, "Bluejay", "showMangohud", &json!(true)).unwrap();
        assert!(hud.starts_with("{\n  \"Bluejay\": {\n    \"showMangohud\": true,\n    \"autoInstallDxvk\": true,"), "{hud}");
        assert_eq!(hud.len(), GAME.len() + "\n    \"showMangohud\": true,".len());
        let env = set_json(GAME, "Bluejay", ENV, &json!([{ "key": "A", "value": "1" }])).unwrap();
        assert!(env.contains("    \"enviromentOptions\": [\n      {\n        \"key\": \"A\",\n        \"value\": \"1\"\n      }\n    ],\n    \"wrapperOptions\": [],"), "{env}");
        let back = set_json(&env, "Bluejay", ENV, &json!([])).unwrap();
        assert_eq!(back, GAME);
        // The tricky text value is not mistaken for structure.
        assert!(on.contains("\"language\": \"a \\\"quoted\\\" } text\""));
        assert!(set_json(GAME, "Other", "useGameMode", &json!(true)).is_err());
        assert!(set_json("[]", "Bluejay", "useGameMode", &json!(true)).is_err());
        let v: Value = serde_json::from_str(&set_json("{\"g\":{}}", "g", "useGameMode", &json!(true)).unwrap()).unwrap();
        assert_eq!(v, json!({ "g": { "useGameMode": true } }));
    }

    #[test]
    fn lists_installed_games_with_their_state() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let p = Platform::simulated(t.path().to_path_buf());
        let mut r = Report::default();
        collect(&p, &home, &facts(false), &mut r);
        assert_eq!(r.launchers.len(), 1);
        assert_eq!(r.launchers[0].name, "Heroic (Flatpak)");
        assert_eq!(r.games.len(), 1, "uninstalled and unreadable entries are skipped");
        let g = &r.games[0];
        assert_eq!((g.title.as_str(), g.runner.as_str()), ("Blue Jay Game", "Proton-CachyOS-latest"));
        assert!(g.locked.is_none());
        let gm = g.options.iter().find(|o| o.id == "gamemode").unwrap();
        assert!(!gm.on && gm.blocked.as_ref().unwrap().contains("not installed"));
    }

    #[test]
    fn switches_write_heroics_own_fields() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let p = Platform::simulated(t.path().to_path_buf());
        let cfg = fs::canonicalize(home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic")).unwrap();
        let file = cfg.join("GamesConfig/Bluejay.json");
        let key = format!("{}|Bluejay", cfg.display());

        // GameMode is missing on this PC: switching it on is refused.
        assert!(set(&p, &home, &facts(false), &key, "gamemode", true).unwrap_err().contains("not installed"));
        assert_eq!(fs::read_to_string(&file).unwrap(), GAME);

        assert_eq!(set(&p, &home, &facts(true), &key, "gamemode", true).unwrap(), "Blue Jay Game");
        set(&p, &home, &facts(true), &key, "mangohud", true).unwrap();
        set(&p, &home, &facts(true), &key, "smooth-motion", true).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["Bluejay"]["useGameMode"], true);
        assert_eq!(v["Bluejay"]["showMangohud"], true);
        assert_eq!(v["Bluejay"][ENV], json!([{ "key": "NVPRESENT_ENABLE_SMOOTH_MOTION", "value": "1" }]));
        assert_eq!(v["Bluejay"]["winePrefix"], "/home/u/Games/Heroic/Prefixes/default/Bluejay");
        assert_eq!(v["version"], "v0");
        assert_eq!(fs::read_to_string(cfg.join("GamesConfig/Bluejay.json.gridlock-bak")).unwrap(), GAME);

        // Proton game: the OpenGL setting is refused.
        assert!(set(&p, &home, &facts(true), &key, "gl-threaded", true).unwrap_err().contains("Proton"));

        set(&p, &home, &facts(true), &key, "smooth-motion", false).unwrap();
        set(&p, &home, &facts(true), &key, "gamemode", false).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["Bluejay"]["useGameMode"], false);
        assert_eq!(v["Bluejay"][ENV], json!([]));
    }

    #[test]
    fn refuses_while_heroic_is_open() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let d = t.path().join("proc/77");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("comm"), "heroic\n").unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let cfg = fs::canonicalize(home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic")).unwrap();
        let e = set(&p, &home, &facts(true), &format!("{}|Bluejay", cfg.display()), "gamemode", true).unwrap_err();
        assert!(e.contains("close Heroic first"), "{e}");
        assert_eq!(fs::read_to_string(cfg.join("GamesConfig/Bluejay.json")).unwrap(), GAME);
        let mut r = Report::default();
        collect(&p, &home, &facts(true), &mut r);
        assert!(r.launchers[0].running && r.games[0].locked.is_some());
    }
}
