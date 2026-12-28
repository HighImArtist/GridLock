//! GridLock — system optimizer, security hardener and WireGuard manager for
//! Linux and Windows. Runs unprivileged.
//!
//! ```text
//! gridlock                 open the window
//! gridlock --probe         print a read-only JSON report and exit
//! gridlock --sim <dir>     simulation: read and write only inside <dir>
//! ```
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod data;
mod icons;
mod panels;
mod probe;
mod theme;
mod widgets;

use gridlock_platform::{Platform, SIM_ENV};

fn main() -> eframe::Result {
    #[cfg(windows)]
    gridlock_platform::windows::harden_dll_search();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut probe = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--probe" => probe = true,
            "--sim" => match it.next() {
                // SAFETY: still single-threaded; nothing else reads the environment yet.
                Some(dir) => unsafe { std::env::set_var(SIM_ENV, dir) },
                None => {
                    eprintln!("--sim needs a directory");
                    std::process::exit(2);
                }
            },
            "--version" => {
                println!("gridlock {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "-h" | "--help" => {
                println!("gridlock [--probe] [--sim <dir>] [--version]");
                return Ok(());
            }
            other => {
                eprintln!("unknown argument {other:?}");
                std::process::exit(2);
            }
        }
    }
    let platform = Platform::from_env();
    if probe {
        println!("{}", serde_json::to_string_pretty(&probe::report(&platform)).unwrap_or_default());
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("GridLock")
            .with_app_id("gridlock")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0]),
        // Direct3D 12 on Windows: OpenGL is missing in virtual machines, over
        // remote desktop and with Windows' basic display driver, and 1.2.0
        // could not open its window there.
        #[cfg(windows)]
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let result = eframe::run_native("GridLock", options, Box::new(|cc| Ok(Box::new(app::GridLockApp::new(cc, platform)))));
    // A Windows program without a console has nowhere to print: say why no
    // window came, instead of closing without a word.
    #[cfg(windows)]
    if let Err(e) = &result {
        gridlock_platform::windows::notice(
            "GridLock could not start",
            &format!(
                "GridLock could not open its window.\n\nIt draws with DirectX 12, which every Windows 10 and 11 has. Install the latest driver for your graphics card (from NVIDIA, AMD or Intel), restart the PC and start GridLock again.\n\nDetails: {e}"
            ),
        );
    }
    result
}

#[cfg(test)]
mod ui_tests {
    //! Drives the real window code offscreen (egui_kittest + wgpu): every
    //! panel renders, and the switch → preview → apply → restore flow works
    //! end to end against a simulated root. No window is opened.
    use super::app::GridLockApp;
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gridlock_platform::Platform;
    use std::path::Path;
    use std::time::Duration;

    fn w(root: &Path, p: &str, s: &str) {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, s).unwrap();
    }

    fn fake_machine() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for (k, v) in [
            ("vm/swappiness", "60"),
            ("vm/max_map_count", "65530"),
            ("kernel/split_lock_mitigate", "1"),
            ("kernel/dmesg_restrict", "1"),
            ("kernel/kptr_restrict", "1"),
            ("net/ipv4/tcp_syncookies", "1"),
        ] {
            w(r, &format!("proc/sys/{k}"), &format!("{v}\n"));
        }
        w(r, "sys/devices/system/cpu/cpufreq/policy0/scaling_governor", "powersave\n");
        w(r, "sys/devices/system/cpu/cpufreq/policy0/scaling_available_governors", "performance powersave\n");
        w(r, "sys/block/nvme0n1/queue/scheduler", "[mq-deadline] none\n");
        w(r, "sys/block/nvme0n1/queue/rotational", "0\n");
        w(r, "sim/power-profile", "balanced");
        let d = "sys/class/drm/card0/device";
        w(r, &format!("{d}/vendor"), "0x1002\n");
        w(r, &format!("{d}/device"), "0x747e\n");
        w(r, &format!("{d}/uevent"), "DRIVER=amdgpu\nPCI_SLOT_NAME=0000:03:00.0\n");
        w(r, &format!("{d}/gpu_busy_percent"), "12\n");
        w(r, &format!("{d}/power_dpm_force_performance_level"), "auto\n");
        w(r, &format!("{d}/pp_power_profile_mode"), " 0 BOOTUP_DEFAULT*:\n 1 3D_FULL_SCREEN :\n");
        w(r, &format!("{d}/hwmon/hwmon1/temp1_input"), "48000\n");
        w(r, &format!("{d}/hwmon/hwmon1/power1_cap"), "263000000\n");
        w(r, &format!("{d}/hwmon/hwmon1/power1_cap_max"), "289000000\n");
        w(r, "usr/share/hwdata/pci.ids", "1002  AMD\n\t747e  Navi 32 [Radeon RX 7800 XT]\n");
        w(r, "sys/module/apparmor/parameters/enabled", "Y\n");
        w(r, "usr/bin/plasmashell", "");
        w(r, "home/.config/kwinrc", "[Plugins]\nblurEnabled=true\n");
        // Two imported tunnels, one up, with remembered locations.
        let k = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
        for (n, ep) in [("nl-ams", "nl-ams.example.net:51820"), ("se-sto", "203.0.113.9:51820")] {
            w(
                r,
                &format!("etc/gridlock/vpn/{n}.conf"),
                &format!("[Interface]\nPrivateKey = {k}\n\n[Peer]\nPublicKey = {k}\nEndpoint = {ep}\nAllowedIPs = 0.0.0.0/0\n"),
            );
        }
        w(r, "sys/class/net/nl-ams/uevent", "DEVTYPE=wireguard\n");
        w(r, "sys/class/net/nl-ams/statistics/rx_bytes", "73400320\n");
        w(r, "sys/class/net/nl-ams/statistics/tx_bytes", "5242880\n");
        w(
            r,
            "vpn-locations.json",
            r#"{"nl-ams":{"host":"nl-ams.example.net","country":"NL","label":"Amsterdam"},"se-sto":{"host":"203.0.113.9","country":"SE","label":"Stockholm"}}"#,
        );
        t
    }

    fn settle(h: &mut Harness<'_, GridLockApp>, what: &str, done: impl Fn(&GridLockApp) -> bool) {
        for _ in 0..400 {
            h.step();
            if done(h.state()) {
                // A dialog that just grew re-centres over the next frames;
                // let the layout settle before the test clicks into it.
                for _ in 0..3 {
                    h.step();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {what}");
    }

    fn shot(h: &mut Harness<'_, GridLockApp>, name: &str) {
        // Only when asked: GRIDLOCK_UI_SHOTS=<dir> saves PNGs for review.
        if let Some(dir) = std::env::var_os("GRIDLOCK_UI_SHOTS") {
            let img = h.render().expect("offscreen render");
            let path = Path::new(&dir).join(format!("{name}.png"));
            std::fs::create_dir_all(&dir).unwrap();
            img.save(&path).unwrap();
        }
    }

    /// Every panel against this machine, for a visual review. Read-only: it
    /// only opens pages, the same scans the app runs when you click them.
    ///
    /// GRIDLOCK_UI_SHOTS=<dir> [GRIDLOCK_UI_SIZE=1920x1040] cargo test -p gridlock-app -- --ignored live_panels
    #[test]
    #[ignore = "reads this machine; run by hand for screenshots"]
    fn live_panels() {
        let size = std::env::var("GRIDLOCK_UI_SIZE").unwrap_or_else(|_| "1180x760".into());
        let (w, hgt) = size.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).unwrap_or((1180.0, 760.0));
        let mut h = Harness::builder().with_size([w, hgt]).build_eframe(|cc| GridLockApp::new(cc, Platform::from_env()));
        settle(&mut h, "first scan", GridLockApp::scanned);
        let labels: Vec<&str> = crate::app::NAV.iter().flat_map(|(_, items)| items.iter().map(|i| i.title)).collect();
        // GRIDLOCK_UI_ONLY=1,10 limits the run to those pages (1-based).
        let only: Vec<usize> =
            std::env::var("GRIDLOCK_UI_ONLY").unwrap_or_default().split(',').filter_map(|n| n.trim().parse().ok()).collect();
        for (i, label) in labels.iter().enumerate() {
            if !only.is_empty() && !only.contains(&(i + 1)) {
                continue;
            }
            let Some(tab) = h.query_by_role_and_label(egui::Role::Tab, label) else { continue };
            tab.click();
            for _ in 0..60 {
                h.step();
                std::thread::sleep(Duration::from_millis(50));
            }
            shot(&mut h, &format!("{:02}-{}", i + 1, label.to_lowercase().replace([' ', '/', '&'], "")));
        }
    }

    #[test]
    fn bundle_previews_applies_and_restores_everything() {
        let t = fake_machine();
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 760.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        h.get_by_role_and_label(egui::Role::Tab, "Game FPS Boost").click();
        h.step();
        h.step();
        h.get_by_role_and_label(egui::Role::Button, "Boost everything").click();
        settle(&mut h, "bundle preview", GridLockApp::bundle_ready);
        shot(&mut h, "09-bundle");
        h.get_by_label("Apply bundle").click();
        h.step();
        settle(&mut h, "bundle apply", |a| a.idle() && a.last_toast().is_some());
        let (msg, ok) = h.state().last_toast().unwrap();
        assert!(ok, "{msg}");
        // The Windows build simulates Windows: its own FPS bundle (registry
        // values in the simulated hive) instead of the Linux files.
        assert!(msg.starts_with(if cfg!(windows) { "Applied 5" } else { "Applied 3" }), "{msg}");
        let rd = |p: &str| std::fs::read_to_string(t.path().join(p)).unwrap();
        #[cfg(not(windows))]
        {
            assert_eq!(rd("proc/sys/vm/swappiness").trim(), "60", "no measured FPS gain: not in the bundle");
            assert_eq!(rd("proc/sys/vm/max_map_count"), "1048576");
            assert_eq!(rd("proc/sys/kernel/split_lock_mitigate"), "0");
            assert_eq!(rd("sim/power-profile"), "performance");
        }
        std::thread::sleep(Duration::from_millis(200));
        h.step();
        h.step();
        h.get_by_role_and_label(egui::Role::Tab, "Restore Points").click();
        h.step();
        h.step();
        h.get_by_label("Restore everything").click();
        for _ in 0..5 {
            h.step();
        }
        // The confirmation dialog has its own "Restore everything" button.
        let buttons = h.query_all_by_label("Restore everything").count();
        assert_eq!(buttons, 2, "confirmation dialog should be open");
        h.query_all_by_label("Restore everything").last().unwrap().click();
        h.step();
        settle(&mut h, "restore all", |a| a.idle() && a.last_toast().is_some_and(|(m, _)| m.contains("Restored")));
        let (msg, ok) = h.state().last_toast().unwrap();
        assert!(ok, "{msg}");
        #[cfg(not(windows))]
        {
            assert_eq!(rd("proc/sys/vm/swappiness").trim(), "60");
            assert_eq!(rd("proc/sys/vm/max_map_count"), "65530");
            assert_eq!(rd("proc/sys/kernel/split_lock_mitigate"), "1");
            assert_eq!(rd("sim/power-profile"), "balanced");
        }
        #[cfg(windows)]
        let _ = rd;
    }

    /// A Steam snap with one game in the fake machine's home folder.
    #[cfg(not(windows))]
    fn fake_steam(r: &Path) -> std::path::PathBuf {
        let steam = "home/snap/steam/common/.local/share/Steam";
        w(
            r,
            &format!("{steam}/steamapps/appmanifest_730.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"name\"\t\t\"Counter-Strike 2\"\n}\n",
        );
        w(
            r,
            &format!("{steam}/steamapps/appmanifest_1493710.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"1493710\"\n\t\"name\"\t\t\"Proton Experimental\"\n}\n",
        );
        let local = format!("{steam}/userdata/100/config/localconfig.vdf");
        w(
            r,
            &local,
            "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-novid\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n",
        );
        w(r, "snap/steam/current/usr/bin/gamemoderun", "");
        w(r, "snap/steam/current/usr/bin/mangohud", "");
        r.join(local)
    }

    #[test]
    #[cfg(not(windows))] // Steam and Heroic files
    fn game_profiles_lists_games_and_switches_one_option() {
        let t = fake_machine();
        let local = fake_steam(t.path());
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 1500.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        h.get_by_role_and_label(egui::Role::Tab, "Game Profiles").click();
        settle(&mut h, "games", |a| a.data.contains_key("games"));
        // The tool is not listed as a game; the game and its launcher are.
        assert!(h.query_by_label("Proton Experimental").is_none());
        h.get_by_label("Counter-Strike 2");
        assert_eq!(h.query_all_by_label("Steam (snap)").count(), 2, "the launcher row and the game's tag");
        // GameMode and MangoHud are missing on the fake machine: both installs are offered.
        assert_eq!(h.query_all_by_role_and_label(egui::Role::Button, "Install").count(), 2);
        h.get_by_role_and_label(egui::Role::Button, "Options").click();
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "20-game-profiles");
        // The fake machine has an AMD card: NVIDIA-only options can't be switched on.
        assert!(h.query_all_by_label("not available").count() >= 2);
        h.get_by_role_and_label(egui::Role::Switch, "GameMode").click();
        h.step();
        settle(&mut h, "switching GameMode on", |a| a.idle() && a.last_toast().is_some());
        let (msg, ok) = h.state().last_toast().unwrap();
        assert!(ok && msg == "GameMode on for Counter-Strike 2", "{msg}");
        let text = std::fs::read_to_string(&local).unwrap();
        assert!(text.contains("\"LaunchOptions\"\t\t\"gamemoderun %command% -novid\""), "{text}");
        assert!(local.with_file_name("localconfig.vdf.gridlock-bak").exists());
        // The page reads the file again and shows the new state.
        settle(&mut h, "games again", |a| a.data.contains_key("games") && a.idle());
        for _ in 0..4 {
            h.step();
        }
        h.get_by_label("On: GameMode");
    }

    /// GameMode installed the way apt leaves it on Ubuntu 26.04: its polkit
    /// rule asks for a group the account is not in.
    #[test]
    #[cfg(not(windows))]
    fn game_profiles_offers_the_gamemode_group_when_it_is_missing() {
        let t = fake_machine();
        fake_steam(t.path());
        let w = |rel: &str, text: &str| {
            let f = t.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        w("usr/bin/gamemoded", "");
        w("usr/share/polkit-1/rules.d/gamemode.rules", "if (subject.isInGroup(\"gamemode\")) return polkit.Result.YES;");
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 1500.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        h.get_by_role_and_label(egui::Role::Tab, "Game Profiles").click();
        settle(&mut h, "games", |a| a.data.contains_key("games"));
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "21-game-profiles-gamemode-group");
        // Only MangoHud is left to install; GameMode gets the group button instead.
        assert_eq!(h.query_all_by_role_and_label(egui::Role::Button, "Install").count(), 1);
        h.get_by_role_and_label(egui::Role::Button, "Add me");
        assert!(h.query_all_by_label_contains("not in the group gamemode").count() >= 1);
    }

    /// Clicking a row's text opens the longer, simpler explanation under it;
    /// clicking again closes it.
    #[test]
    #[cfg(not(windows))]
    fn clicking_a_rows_text_opens_and_closes_its_explanation() {
        let t = fake_machine();
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 1400.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        h.get_by_role_and_label(egui::Role::Tab, "Game FPS Boost").click();
        for _ in 0..4 {
            h.step();
        }
        let name = "Keep programs in RAM longer (swappiness 10)";
        assert!(h.query_by_label("In plain words").is_none(), "closed until asked for");
        h.get_by_role_and_label(egui::Role::Label, name).click();
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "22-explanation-open");
        h.get_by_label("In plain words");
        h.get_by_label("Good for");
        h.get_by_label("Keep in mind");
        h.get_by_label("To undo");
        // The exact change on this machine is part of it.
        h.get_by_label("What changes on this PC");
        assert_eq!(h.query_all_by_label_contains("sysctl vm.swappiness: 60 → 10").count(), 1);
        h.get_by_role_and_label(egui::Role::Label, name).click();
        for _ in 0..4 {
            h.step();
        }
        assert!(h.query_by_label("In plain words").is_none(), "a second click closes it");
    }

    /// Every character GridLock's own text uses can be drawn by the fonts it
    /// brings along. One that can't shows as an empty box on a system without
    /// a symbol font (found in the VM: two marks in the latency chart's
    /// legend, which only appear with real measurements).
    #[test]
    fn every_character_in_gridlocks_text_has_a_glyph() {
        fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), &mut files);
        if cfg!(windows) && files.is_empty() {
            return; // built elsewhere (cross-compiled): the sources are not here
        }
        assert!(files.len() > 50, "found only {} source files", files.len());
        let mut used: std::collections::BTreeMap<char, String> = std::collections::BTreeMap::new();
        for f in &files {
            for (n, line) in std::fs::read_to_string(f).unwrap_or_default().lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                let code = line.split(" // ").next().unwrap_or(line);
                // Icons live in the private-use area and have their own font.
                for c in code.chars().filter(|c| !c.is_ascii() && !('\u{e000}'..='\u{f8ff}').contains(c)) {
                    used.entry(c).or_insert_with(|| format!("{}:{}", f.display(), n + 1));
                }
            }
        }
        let t = fake_machine();
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([400.0, 300.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        h.step();
        // The OS symbol font ("symbols") is a bonus that a bare system does
        // not have: the fonts GridLock brings along have to be enough.
        let bundled = h.ctx.fonts_mut(|f| f.characters(&egui::FontFamily::Proportional).clone());
        let missing: Vec<String> = used
            .iter()
            .filter(|(c, _)| !bundled.get(c).is_some_and(|fonts| fonts.iter().any(|name| name != "symbols")))
            .map(|(c, at)| format!("{c:?} (U+{:04X}) at {at}", *c as u32))
            .collect();
        assert!(missing.is_empty(), "the fonts can't draw: {missing:#?}");
    }

    /// Windows: a PC with an NVIDIA card gets NVIDIA's newest driver on the
    /// Drivers page after Check NVIDIA, and the install asks before it runs.
    #[test]
    #[cfg(windows)]
    fn drivers_page_offers_the_nvidia_driver_install() {
        let t = fake_machine();
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 1000.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        // The simulated Windows has no graphics card: give it one.
        h.state_mut().scan.as_mut().expect("scanned").gpus.push(gridlock_gpu::GpuInfo {
            vendor: gridlock_gpu::Vendor::Nvidia,
            name: "NVIDIA GeForce RTX 4070".into(),
            pci_slot: None,
            driver: Some("nvidia".into()),
            // The way Device Manager writes 620.73.
            driver_version: Some("32.0.16.2073".into()),
            vram_total_mb: Some(12 * 1024),
            nvidia_uuid: None,
            drm_card: None,
            source: "test".into(),
        });
        // The menu gains "NVIDIA Optimizer": let it lay out before clicking.
        for _ in 0..4 {
            h.step();
        }
        h.get_by_role_and_label(egui::Role::Tab, "Troubleshooter").click();
        for _ in 0..4 {
            h.step();
        }
        h.get_by_role_and_label(egui::Role::Tab, "Drivers").click();
        for _ in 0..6 {
            h.step();
        }
        assert_eq!(h.query_all_by_label_contains("Driver 620.73 is in use.").count(), 1);
        // NVIDIA is not asked until the button is pressed.
        assert_eq!(h.query_all_by_label_contains("not checked yet").count(), 1);
        assert!(h.query_by_role_and_label(egui::Role::Button, "Download and install").is_none());
        h.get_by_role_and_label(egui::Role::Button, "Check NVIDIA").click();
        settle(&mut h, "NVIDIA's answer", |a| a.data.contains_key("nvidia.driver"));
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "23-nvidia-driver");
        assert_eq!(h.query_all_by_label_contains("NVIDIA's newest driver: 621.47").count(), 1);
        assert_eq!(h.query_all_by_label_contains("GeForce Game Ready Driver").count(), 1);
        h.get_by_role_and_label(egui::Role::Button, "Download and install").click();
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "24-nvidia-driver-confirm");
        assert!(h.query_all_by_label_contains("checks that NVIDIA signed it").count() >= 1);
    }

    /// A PC with an NVIDIA card gets the NVIDIA section on the Drivers page:
    /// what the distribution offers with an Update button, and NVIDIA's
    /// newest only after Check NVIDIA is pressed.
    #[test]
    #[cfg(not(windows))]
    fn drivers_page_offers_the_nvidia_driver_update() {
        let t = fake_machine();
        std::fs::write(t.path().join("sys/class/drm/card0/device/vendor"), "0x10de\n").unwrap();
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 1300.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        h.get_by_role_and_label(egui::Role::Tab, "Troubleshooter").click();
        for _ in 0..4 {
            h.step();
        }
        h.get_by_role_and_label(egui::Role::Tab, "Drivers & firmware").click();
        settle(&mut h, "the installed driver packages", |a| a.data.contains_key("nvidia.local"));
        for _ in 0..4 {
            h.step();
        }
        let series = "From your distribution: nvidia-driver-620-open";
        h.get_by_role_and_label(egui::Role::Label, series);
        assert_eq!(h.query_all_by_label_contains("Version 620.85.02 is ready").count(), 1);
        // NVIDIA is not asked until the button is pressed.
        assert_eq!(h.query_all_by_label_contains("not checked yet").count(), 1);
        h.get_by_role_and_label(egui::Role::Button, "Check NVIDIA").click();
        settle(&mut h, "NVIDIA's answer", |a| a.data.contains_key("nvidia.driver"));
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "23-nvidia-driver");
        assert_eq!(h.query_all_by_label_contains("NVIDIA's newest driver: 620.85.02").count(), 1);
        assert_eq!(h.query_all_by_label_contains("not NVIDIA's own installer file").count(), 1);
        // The explanation lists the exact packages that would change.
        h.get_by_role_and_label(egui::Role::Label, series).click();
        for _ in 0..4 {
            h.step();
        }
        h.get_by_label("What would change on this PC");
        assert_eq!(h.query_all_by_label_contains("nvidia-driver-620-open: 620.73.04 → 620.85.02").count(), 1);
        // Update asks before it does anything.
        h.get_by_role_and_label(egui::Role::Button, "Update").click();
        for _ in 0..4 {
            h.step();
        }
        shot(&mut h, "24-nvidia-driver-confirm");
        assert!(h.query_all_by_label_contains("Restart the PC straight after").count() >= 1);
    }

    #[test]
    #[cfg(not(windows))] // Linux pages and files (sysctl, CAKE)
    fn panels_render_and_a_tweak_applies_and_restores() {
        let t = fake_machine();
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 760.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        shot(&mut h, "01-dashboard");
        for (i, label) in [
            "System Monitor",
            "Security Center",
            "EXE Interceptor",
            "VPN Manager",
            "Overclock Suite",
            "AMD Optimizer",
            "Display & Monitors",
            "MSI / IRQ Affinity",
            "System Tweaks",
            "Restore Points",
            crate::app::REGISTRY_TITLE,
            "Network & Latency",
            "Game FPS Boost",
            "DeBloater",
            "Troubleshooter",
            "Theme Builder",
        ]
        .iter()
        .enumerate()
        {
            h.get_by_role_and_label(egui::Role::Tab, label).click();
            for _ in 0..20 {
                h.step();
                std::thread::sleep(Duration::from_millis(5));
            }
            shot(&mut h, &format!("{:02}-{}", i + 2, label.to_lowercase().replace([' ', '/', '&'], "")));
        }
        // NVIDIA isn't listed on a machine without an NVIDIA card.
        assert!(h.query_by_role_and_label(egui::Role::Tab, "NVIDIA Optimizer").is_none());

        // Kernel Settings → Advanced → swappiness switch → preview → apply.
        h.get_by_role_and_label(egui::Role::Tab, crate::app::REGISTRY_TITLE).click();
        h.step();
        h.step();
        h.get_by_role_and_label(egui::Role::Tab, "Advanced").click();
        h.step();
        h.step();
        shot(&mut h, "02b-tweaks-advanced");
        let name = "Keep programs in RAM longer (swappiness 10)";
        h.get_by_role_and_label(egui::Role::Switch, name).click();
        settle(&mut h, "preview", GridLockApp::preview_ready);
        shot(&mut h, "08-preview");
        h.get_by_label("Apply").click();
        h.step();
        settle(&mut h, "apply", |a| a.idle() && a.last_toast().is_some());
        let (msg, ok) = h.state().last_toast().unwrap();
        assert!(ok, "{msg}");
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/swappiness")).unwrap(), "10");
        settle(&mut h, "rescan", |_| true);
        std::thread::sleep(Duration::from_millis(200));
        h.step();
        h.step();

        h.get_by_role_and_label(egui::Role::Tab, "Restore Points").click();
        h.step();
        h.step();
        shot(&mut h, "20-restore-held");
        h.get_by_label("Restore").click();
        h.step();
        settle(&mut h, "restore", |a| a.idle() && a.last_toast().is_some_and(|(m, _)| m.starts_with("Restored")));
        let (msg, ok) = h.state().last_toast().unwrap();
        assert!(ok, "{msg}");
        assert_eq!(std::fs::read_to_string(t.path().join("proc/sys/vm/swappiness")).unwrap(), "60");
    }

    /// Network & Latency: a saved result is graded and shown, and the CAKE
    /// switch is sized from it (90% of the measured upload), applied through
    /// the usual preview, and restored.
    #[test]
    #[cfg(not(windows))] // Linux pages and files (sysctl, CAKE)
    fn latency_page_sizes_the_upload_shaper_from_the_last_test() {
        let t = fake_machine();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let stats = |p50: f64| {
            serde_json::json!({ "scheduled": 120, "samples": 118, "answered": 118, "lost": 0, "errors": 1, "skipped": 1,
            "coverage": 0.98, "loss_pct": 0.0, "p50": p50, "p90": p50 + 9.0, "max": p50 + 30.0, "at_least": {}, "jitter": 2.1, "spikes": 3 })
        };
        let timeline: Vec<serde_json::Value> = (0..300)
            .map(|i| {
                let t = i * 100;
                let v = if (5_000..17_000).contains(&t) {
                    60.0 + (i % 7) as f64
                } else if t >= 19_000 {
                    30.0 + (i % 5) as f64
                } else {
                    12.0
                };
                if i == 120 { serde_json::json!([t, null, "lost"]) } else { serde_json::json!([t, v, "ok"]) }
            })
            .collect();
        let last = serde_json::json!({ "schema": 2, "ok": true, "finished_at": now - 60, "duration_ms": 31_000, "server": "speed.cloudflare.com",
            "server_ip": "104.16.0.1", "colo": "AMS", "gateway": "192.168.1.1",
            "path": { "if_index": null, "adapter": "eth0", "adapter_desc": null, "medium": "ethernet", "band": null, "vpn": false },
            "idle": stats(12.0), "download": stats(62.0), "upload": stats(32.0), "gw_idle": stats(1.0), "gw_download": stats(1.2), "gw_upload": stats(1.1),
            "down_mbps": 480.0, "up_mbps": 20.0,
            "down_load": { "ran": true, "valid": true, "reasons": [], "doubts": [], "notes": [], "other_mbps": 0.4 },
            "up_load": { "ran": true, "valid": true, "reasons": [], "doubts": [], "notes": [] },
            "grade": "B", "grade_p90": "C", "verdict": "delay", "incomplete": false, "down_added_ms": 50.0, "up_added_ms": 20.0,
            "down_added_p90_ms": 60.0, "up_added_p90_ms": 25.0, "gw_added_ms": 0.2, "bottleneck": "router", "bottleneck_dir": "download",
            "isolated_spikes": 0, "timeline": timeline,
            "phases": [{ "name": "idle", "start_ms": 0, "measure_ms": 0, "end_ms": 5000 }, { "name": "download", "start_ms": 5000, "measure_ms": 7000, "end_ms": 17000 },
                       { "name": "cooldown", "start_ms": 17000, "measure_ms": 17000, "end_ms": 19000 }, { "name": "upload", "start_ms": 19000, "measure_ms": 21000, "end_ms": 31000 }],
            "warnings": [] });
        let mut older = gridlock_platform::latency::model::history_entry(&last);
        older["t"] = serde_json::json!((now - 86_400) * 1000);
        older["adapter"] = serde_json::json!("wlan0");
        older["medium"] = serde_json::json!("wifi");
        let saved = serde_json::json!({ "last": last, "history": [gridlock_platform::latency::model::history_entry(&last), older] });
        w(t.path(), "latency.json", &saved.to_string());
        w(t.path(), "sim/qdisc-eth0", "fq_codel");
        w(t.path(), "sim/wifi-powersave-eth0", "on");
        let platform = Platform::simulated(t.path().to_path_buf());
        let mut h = Harness::builder().with_size([1180.0, 2600.0]).build_eframe(|cc| GridLockApp::new(cc, platform));
        settle(&mut h, "first scan", GridLockApp::scanned);
        h.get_by_role_and_label(egui::Role::Tab, "Network & Latency").click();
        for _ in 0..30 {
            h.step();
            std::thread::sleep(Duration::from_millis(5));
        }
        shot(&mut h, "30-latency");
        assert!(h.query_by_label_contains("Under GridLock's load").is_some(), "graded headline");
        assert!(h.query_by_label_contains("different path").is_some(), "history compares paths");
        let name = "Shape this PC's uploads with CAKE";
        h.get_by_role_and_label(egui::Role::Switch, name).click();
        settle(&mut h, "preview", GridLockApp::preview_ready);
        h.get_by_label("Apply").click();
        h.step();
        settle(&mut h, "apply", |a| a.idle() && a.last_toast().is_some());
        let (msg, ok) = h.state().last_toast().unwrap();
        assert!(ok, "{msg}");
        assert_eq!(std::fs::read_to_string(t.path().join("sim/qdisc-eth0")).unwrap(), "cake:18");
        settle(&mut h, "rescan", |_| true);
        std::thread::sleep(Duration::from_millis(200));
        for _ in 0..10 {
            h.step();
        }
        h.get_by_role_and_label(egui::Role::Tab, "Restore Points").click();
        h.step();
        h.step();
        h.get_by_label("Restore").click();
        h.step();
        settle(&mut h, "restore", |a| a.idle() && a.last_toast().is_some_and(|(m, _)| m.starts_with("Restored")));
        assert_eq!(std::fs::read_to_string(t.path().join("sim/qdisc-eth0")).unwrap(), "fq_codel");
    }
}
