//! Steam on Linux: where it is installed, which games it has, and each
//! game's launch options in `userdata/<account>/config/localconfig.vdf`.

use super::launch;
use super::vdf::{self, Node};
use super::{Facts, Game, LauncherInfo, OptState, Packaging, Report, Store, is_running, read_small, replace_file};
use crate::Platform;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_CONFIG: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST: u64 = 1024 * 1024;
const APPS: [&str; 5] = ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"];
/// SteamID64 of account number 0.
const ID64_BASE: u64 = 76_561_197_960_265_728;

pub struct Root {
    pub path: PathBuf,
    pub pack: Packaging,
}

/// Steam's data folders under this home. One installation reached through
/// several links counts once.
pub fn roots(home: &Path) -> Vec<Root> {
    let mut out: Vec<Root> = Vec::new();
    for rel in [
        ".local/share/Steam",
        ".steam/steam",
        ".steam/root",
        ".steam/debian-installation",
        "snap/steam/common/.local/share/Steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        ".var/app/com.valvesoftware.Steam/data/Steam",
    ] {
        let Ok(path) = fs::canonicalize(home.join(rel)) else { continue };
        if !path.join("steamapps").is_dir() || out.iter().any(|r| r.path == path) {
            continue;
        }
        let s = path.to_string_lossy();
        let pack = if s.contains("/snap/steam/") {
            Packaging::Snap
        } else if s.contains("/.var/app/com.valvesoftware.Steam/") {
            Packaging::Flatpak
        } else {
            Packaging::Native
        };
        out.push(Root { path, pack });
    }
    out
}

fn load(path: &Path, max: u64) -> Option<Node> {
    vdf::parse(&read_small(path, max)?).ok()
}

/// Library folders of one installation (its own folder first).
fn libraries(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    if let Some(t) = load(&root.join("steamapps/libraryfolders.vdf"), MAX_MANIFEST) {
        for (_, lib) in t.get(&["libraryfolders"]).map(Node::entries).unwrap_or_default() {
            let Some(p) = lib.text(&["path"]).map(PathBuf::from) else { continue };
            let p = fs::canonicalize(&p).unwrap_or(p);
            if p.is_absolute() && p.join("steamapps").is_dir() && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Steam's own tools show up as "games" in the library; they are not.
fn is_tool(appid: &str, name: &str) -> bool {
    appid == "228980" || ["Proton ", "Steam Linux Runtime", "Steamworks Common"].iter().any(|p| name.starts_with(p))
}

pub struct App {
    pub id: String,
    pub name: String,
    /// The game has a Proton prefix, so it is a Windows game.
    pub proton: bool,
}

pub fn apps(root: &Path) -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for lib in libraries(root) {
        let Ok(rd) = fs::read_dir(lib.join("steamapps")) else { continue };
        for e in rd.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(id) = name.strip_prefix("appmanifest_").and_then(|n| n.strip_suffix(".acf")) else { continue };
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) || out.iter().any(|a| a.id == id) {
                continue;
            }
            let Some(t) = load(&e.path(), MAX_MANIFEST) else { continue };
            let Some(title) = t.text(&["AppState", "name"]) else { continue };
            if is_tool(id, title) {
                continue;
            }
            out.push(App { id: id.to_string(), name: title.to_string(), proton: lib.join("steamapps/compatdata").join(id).is_dir() });
        }
    }
    out
}

/// The signed-in account's `localconfig.vdf`: the one marked most recent in
/// `loginusers.vdf`, else the one changed last.
pub fn localconfig(root: &Path) -> Option<PathBuf> {
    let file = |account: &str| root.join("userdata").join(account).join("config/localconfig.vdf");
    if let Some(t) = load(&root.join("config/loginusers.vdf"), MAX_MANIFEST) {
        for (id64, user) in t.get(&["users"]).map(Node::entries).unwrap_or_default() {
            if user.text(&["MostRecent"]) != Some("1") {
                continue;
            }
            if let Some(account) = id64.parse::<u64>().ok().and_then(|n| n.checked_sub(ID64_BASE)) {
                let f = file(&account.to_string());
                if f.is_file() {
                    return Some(f);
                }
            }
        }
    }
    let rd = fs::read_dir(root.join("userdata")).ok()?;
    rd.filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n != "0" && n.bytes().all(|b| b.is_ascii_digit()))
        .map(|n| file(&n))
        .filter_map(|f| Some((fs::metadata(&f).ok()?.modified().ok()?, f)))
        .max_by_key(|(t, _)| *t)
        .map(|(_, f)| f)
}

/// The Proton build Steam is set to use for this game.
fn runner(config: Option<&Node>, app: &App) -> String {
    let map = |id: &str| {
        config
            .and_then(|c| c.text(&["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping", id, "name"]))
            .filter(|n| !n.is_empty())
            .map(str::to_string)
    };
    match (map(&app.id), app.proton) {
        (Some(tool), _) => tool,
        (None, true) => map("0").unwrap_or_else(|| "Proton (Steam's default)".into()),
        (None, false) => "Linux version".into(),
    }
}

const RUNNING: &str = "Steam is open. It writes this file from memory when it closes, which would undo the change: close Steam first, or copy the launch options into the game's Properties in Steam.";

pub fn collect(p: &Platform, home: &Path, f: &Facts, out: &mut Report) {
    let running = is_running(p.root(), &["steam"]);
    for root in roots(home) {
        let apps = apps(&root.path);
        let local = localconfig(&root.path);
        let tree = local.as_deref().and_then(|l| load(l, MAX_CONFIG));
        let config = load(&root.path.join("config/config.vdf"), MAX_CONFIG);
        let name = format!("Steam{}", root.pack.label());
        let note = match (root.pack, &tree) {
            (_, None) => Some("No signed-in account found here, so launch options can't be read.".to_string()),
            (Packaging::Snap, _) => {
                Some("Valve does not support the snap and asks Ubuntu users to install its own .deb package instead.".to_string())
            }
            _ => None,
        };
        out.launchers.push(LauncherInfo { name: name.clone(), path: root.path.display().to_string(), running, games: apps.len(), note });
        for app in apps {
            let current = tree.as_ref().map(|t| launch_options(t, &app.id).to_string());
            let script = current.as_deref().and_then(launch::refusal);
            let locked = match (&current, script, running) {
                (None, ..) => Some("Sign in to Steam once so this game's settings exist.".to_string()),
                (_, Some(why), _) => Some(format!("GridLock leaves these launch options alone: {why}.")),
                (_, None, true) => Some(RUNNING.to_string()),
                _ => None,
            };
            let options = super::OPTIONS
                .iter()
                .map(|o| {
                    let word = super::word(o.id).expect("every option has a word");
                    let cur = current.as_deref().unwrap_or("");
                    let on = launch::has(cur, word);
                    OptState {
                        id: o.id,
                        on,
                        blocked: super::blocked(o.id, Store::Steam, root.pack, app.proton, f),
                        preview: launch::set(cur, word, !on).ok(),
                    }
                })
                .collect();
            out.games.push(Game {
                key: format!("steam|{}|{}", root.path.display(), app.id),
                title: app.name.clone(),
                launcher: name.clone(),
                runner: runner(config.as_ref(), &app),
                launch: current,
                locked,
                options,
            });
        }
    }
}

fn launch_options<'a>(tree: &'a Node, appid: &str) -> &'a str {
    let mut path = APPS.to_vec();
    path.extend([appid, "LaunchOptions"]);
    tree.text(&path).unwrap_or("")
}

/// `rest` = `<root path>|<appid>`. Returns the game's title.
pub fn set(p: &Platform, home: &Path, f: &Facts, rest: &str, opt: &str, on: bool) -> Result<String, String> {
    let (root_path, appid) = rest.rsplit_once('|').ok_or("Unknown game.")?;
    let root = roots(home).into_iter().find(|r| r.path == Path::new(root_path)).ok_or("That Steam installation is gone.")?;
    let app = apps(&root.path).into_iter().find(|a| a.id == appid).ok_or("That game is no longer installed.")?;
    let word = super::word(opt).ok_or("Unknown option.")?;
    if on && let Some(why) = super::blocked(opt, Store::Steam, root.pack, app.proton, f) {
        return Err(why);
    }
    let steam_open = || is_running(p.root(), &["steam"]);
    if steam_open() {
        return Err(RUNNING.into());
    }
    let file = localconfig(&root.path).ok_or("No signed-in Steam account found.")?;
    let text = read_small(&file, MAX_CONFIG).ok_or("Couldn't read Steam's settings file.")?;
    let tree = vdf::parse(&text).map_err(|e| format!("Steam's settings file could not be read: {e}"))?;
    let current = launch_options(&tree, &app.id);
    let new = launch::set(current, word, on).map_err(|why| format!("GridLock leaves these launch options alone: {why}."))?;
    if new == current {
        return Ok(app.name);
    }
    let mut path = APPS.to_vec();
    path.extend([app.id.as_str(), "LaunchOptions"]);
    let edited = vdf::set_value(&text, &path, &new)?;
    // Steam may have been started while we worked.
    if steam_open() {
        return Err(RUNNING.into());
    }
    replace_file(&file, &edited)?;
    Ok(app.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Steam snap with two games, one tool, a second library, two
    /// accounts (the older one is the signed-in one).
    pub fn fixture(root: &Path) -> PathBuf {
        let home = root.join("home");
        let steam = home.join("snap/steam/common/.local/share/Steam");
        let lib2 = root.join("games/SteamLibrary");
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        let manifest = |id: &str, name: &str| {
            format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"x\"\n}}\n")
        };
        w(steam.join("steamapps/appmanifest_730.acf"), &manifest("730", "Counter-Strike 2"));
        w(steam.join("steamapps/appmanifest_1493710.acf"), &manifest("1493710", "Proton Experimental"));
        w(steam.join("steamapps/appmanifest_228980.acf"), &manifest("228980", "Steamworks Common Redistributables"));
        w(lib2.join("steamapps/appmanifest_1091500.acf"), &manifest("1091500", "Cyberpunk 2077"));
        fs::create_dir_all(lib2.join("steamapps/compatdata/1091500")).unwrap();
        w(
            steam.join("steamapps/libraryfolders.vdf"),
            &format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
                steam.display(),
                lib2.display()
            ),
        );
        w(
            steam.join("config/loginusers.vdf"),
            "\"users\"\n{\n\t\"76561197960265828\"\n\t{\n\t\t\"MostRecent\"\t\t\"1\"\n\t}\n\t\"76561197960265928\"\n\t{\n\t\t\"MostRecent\"\t\t\"0\"\n\t}\n}\n",
        );
        w(
            steam.join("config/config.vdf"),
            "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n\t\t\t\t\t\"1091500\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"proton_experimental\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n",
        );
        let local = |opts: &str| {
            format!(
                "\"UserLocalConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"{opts}\"\n\t\t\t\t\t}}\n\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
            )
        };
        // Account 100 is the signed-in one; 200 was written later.
        w(steam.join("userdata/100/config/localconfig.vdf"), &local("-novid"));
        w(steam.join("userdata/200/config/localconfig.vdf"), &local("-other"));
        // What the Steam snap carries.
        w(root.join("snap/steam/current/usr/bin/gamemoderun"), "");
        w(root.join("snap/steam/current/usr/bin/mangohud"), "");
        home
    }

    fn facts() -> Facts {
        Facts {
            host_gamemode: false,
            host_mangohud: false,
            flatpak_mangohud: false,
            snap_gamemode: true,
            snap_mangohud: true,
            nvidia: true,
            rtx40: true,
            gamemode_missing_group: None,
        }
    }

    fn proc(root: &Path, pid: u32, comm: &str) {
        let d = root.join("proc").join(pid.to_string());
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
    }

    #[test]
    fn finds_games_skips_tools_and_reads_launch_options() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let p = Platform::simulated(t.path().to_path_buf());
        let mut r = Report::default();
        collect(&p, &home, &facts(), &mut r);
        assert_eq!(r.launchers.len(), 1);
        assert_eq!(r.launchers[0].name, "Steam (snap)");
        assert_eq!(r.launchers[0].games, 2);
        assert!(r.launchers[0].note.as_ref().unwrap().contains(".deb"));
        let titles: Vec<&str> = r.games.iter().map(|g| g.title.as_str()).collect();
        assert!(titles.contains(&"Counter-Strike 2") && titles.contains(&"Cyberpunk 2077"), "{titles:?}");
        let cs = r.games.iter().find(|g| g.title == "Counter-Strike 2").unwrap();
        assert_eq!(cs.launch.as_deref(), Some("-novid"), "the signed-in account, not the newest file");
        assert_eq!(cs.runner, "Linux version");
        assert!(cs.locked.is_none());
        let gm = cs.options.iter().find(|o| o.id == "gamemode").unwrap();
        assert!(!gm.on && gm.blocked.is_none());
        assert_eq!(gm.preview.as_deref(), Some("gamemoderun %command% -novid"));
        let cp = r.games.iter().find(|g| g.title == "Cyberpunk 2077").unwrap();
        assert_eq!(cp.runner, "proton_experimental");
        assert_eq!(cp.launch.as_deref(), Some(""));
        assert!(cp.options.iter().find(|o| o.id == "gl-threaded").unwrap().blocked.as_ref().unwrap().contains("Proton"));
    }

    #[test]
    fn writes_one_value_keeps_a_copy_and_undoes_cleanly() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let p = Platform::simulated(t.path().to_path_buf());
        let steam = fs::canonicalize(home.join("snap/steam/common/.local/share/Steam")).unwrap();
        let file = steam.join("userdata/100/config/localconfig.vdf");
        let other = steam.join("userdata/200/config/localconfig.vdf");
        let before = fs::read_to_string(&file).unwrap();
        let key = format!("{}|730", steam.display());

        assert_eq!(set(&p, &home, &facts(), &key, "gamemode", true).unwrap(), "Counter-Strike 2");
        let after = fs::read_to_string(&file).unwrap();
        assert!(after.contains("\"LaunchOptions\"\t\t\"gamemoderun %command% -novid\""), "{after}");
        assert_eq!(fs::read_to_string(file.with_file_name("localconfig.vdf.gridlock-bak")).unwrap(), before);
        assert!(fs::read_to_string(&other).unwrap().contains("-other"), "the other account is untouched");

        // A game that never had launch options gets the key added.
        let key2 = format!("{}|1091500", steam.display());
        set(&p, &home, &facts(), &key2, "smooth-motion", true).unwrap();
        let mut r = Report::default();
        collect(&p, &home, &facts(), &mut r);
        let cp = r.games.iter().find(|g| g.title == "Cyberpunk 2077").unwrap();
        assert_eq!(cp.launch.as_deref(), Some("NVPRESENT_ENABLE_SMOOTH_MOTION=1 %command%"));
        assert!(cp.options.iter().find(|o| o.id == "smooth-motion").unwrap().on);

        // Off again: the first game's own argument is all that is left.
        set(&p, &home, &facts(), &key, "gamemode", false).unwrap();
        set(&p, &home, &facts(), &key2, "smooth-motion", false).unwrap();
        let end = vdf::parse(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(launch_options(&end, "730"), "%command% -novid");
        assert_eq!(launch_options(&end, "1091500"), "");
    }

    #[test]
    fn refuses_while_steam_runs_and_what_this_pc_lacks() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let p = Platform::simulated(t.path().to_path_buf());
        let steam = fs::canonicalize(home.join("snap/steam/common/.local/share/Steam")).unwrap();
        let file = steam.join("userdata/100/config/localconfig.vdf");
        let before = fs::read_to_string(&file).unwrap();
        let key = format!("{}|730", steam.display());

        // Proton's steam.exe is not Steam.
        proc(t.path(), 41, "steam.exe");
        assert!(set(&p, &home, &facts(), &key, "mangohud", true).is_ok());
        fs::write(&file, &before).unwrap();

        proc(t.path(), 42, "steam");
        let e = set(&p, &home, &facts(), &key, "gamemode", true).unwrap_err();
        assert!(e.contains("close Steam first"), "{e}");
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
        let mut r = Report::default();
        collect(&p, &home, &facts(), &mut r);
        assert!(r.launchers[0].running && r.games.iter().all(|g| g.locked.is_some()));
        fs::remove_dir_all(t.path().join("proc/42")).unwrap();

        let mut none = facts();
        none.rtx40 = false;
        assert!(set(&p, &home, &none, &key, "smooth-motion", true).unwrap_err().contains("RTX 40"));
        assert!(set(&p, &home, &facts(), &format!("{}|999", steam.display()), "gamemode", true).is_err());
        assert!(set(&p, &home, &facts(), "/somewhere/else|730", "gamemode", true).is_err());
        assert!(set(&p, &home, &facts(), &key, "nope", true).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
    }

    #[test]
    fn script_launch_options_are_shown_but_never_edited() {
        let t = tempfile::tempdir().unwrap();
        let home = fixture(t.path());
        let p = Platform::simulated(t.path().to_path_buf());
        let steam = fs::canonicalize(home.join("snap/steam/common/.local/share/Steam")).unwrap();
        let file = steam.join("userdata/100/config/localconfig.vdf");
        let text = fs::read_to_string(&file).unwrap().replace("-novid", "echo start; %command%");
        fs::write(&file, &text).unwrap();
        let mut r = Report::default();
        collect(&p, &home, &facts(), &mut r);
        let cs = r.games.iter().find(|g| g.title == "Counter-Strike 2").unwrap();
        assert!(cs.locked.as_ref().unwrap().contains("shell script"));
        assert!(cs.options.iter().all(|o| o.preview.is_none()));
        assert!(set(&p, &home, &facts(), &format!("{}|730", steam.display()), "gamemode", true).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}
