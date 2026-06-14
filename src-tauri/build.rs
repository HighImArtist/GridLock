fn main() {
    // NOTE: secrets are NO LONGER embedded at build time. The VirusTotal API key
    // is bring-your-own-key, stored per-machine in Windows Credential Manager at
    // runtime (see scanner::vt_api_key) — nothing sensitive is baked into the
    // public binary.

    // GridLock writes HKLM (registry tweaks, FPS-boost scheduler), drives WFP and
    // applies WDAC policy — all of which require administrator rights. Embed a
    // manifest so the app always launches elevated (UAC) instead of silently
    // failing every HKLM Set-ItemProperty. `app_manifest` replaces tauri's default
    // manifest, so the DPI/long-path/common-controls settings live in the file too.
    println!("cargo:rerun-if-changed=gridlock.exe.manifest");
    let windows = tauri_build::WindowsAttributes::new()
        .app_manifest(include_str!("gridlock.exe.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("failed to run tauri-build");
}
