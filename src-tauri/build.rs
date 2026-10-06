fn main() {
    // NOTE: secrets are NO LONGER embedded at build time. The VirusTotal API key
    // is bring-your-own-key, stored per-machine in Windows Credential Manager at
    // runtime (see scanner::vt_api_key) — nothing sensitive is baked into the
    // public binary.

    // Embed GridLock's own manifest. It is asInvoker BY DESIGN: the app starts
    // without admin (HKCU tweaks work as-is) and elevates on demand via its
    // "Restart as Administrator" flow (relaunch_as_admin) for HKLM/WFP/WDAC work.
    // `app_manifest` replaces tauri's default manifest, so the DPI/long-path/
    // common-controls settings live in the file too.
    //
    // NOTE: tauri-build requires the externalBin sidecar
    // (binaries/gridlock-svc-<target-triple>.exe, gitignored) to exist or this
    // fails with ResourcePathNotFound — run build-msi.ps1 once on a fresh clone.
    println!("cargo:rerun-if-changed=gridlock.exe.manifest");
    let windows = tauri_build::WindowsAttributes::new()
        .app_manifest(include_str!("gridlock.exe.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("failed to run tauri-build");
}
