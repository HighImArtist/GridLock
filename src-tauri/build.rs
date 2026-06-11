use std::fs;

fn main() {
    // Load src-tauri/.env (gitignored) and expose its keys to the crate
    // at compile time via env!()/option_env!(). The key is baked into the
    // binary, never committed to source control.
    if let Ok(contents) = fs::read_to_string(".env") {
        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                println!("cargo:rustc-env={}={}", k.trim(), v.trim());
            }
        }
    }
    println!("cargo:rerun-if-changed=.env");

    tauri_build::build()
}
