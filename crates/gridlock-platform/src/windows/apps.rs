//! Installed Store (Appx) packages and winget programs for the DeBloater
//! (read-only).

use std::collections::HashSet;

/// Lower-cased names of every Appx package installed for this user.
pub fn appx_names() -> Result<HashSet<String>, String> {
    let (out, err, ok) = super::compat::ps("$ErrorActionPreference='SilentlyContinue'; Get-AppxPackage | ForEach-Object { $_.Name }");
    if !ok && out.is_empty() {
        return Err(if err.is_empty() { "couldn't list installed apps".into() } else { err });
    }
    Ok(out.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect())
}

/// `winget.exe`: an App Execution Alias in the user's WindowsApps folder.
pub fn winget_exe() -> Result<std::path::PathBuf, String> {
    let local = super::known_folder(&::windows::Win32::UI::Shell::FOLDERID_LocalAppData).ok_or("couldn't find your AppData folder")?;
    let exe = local.join("Microsoft\\WindowsApps\\winget.exe");
    if exe.exists() { Ok(exe) } else { Err("winget (App Installer) isn't installed — get it from the Microsoft Store".into()) }
}

/// Lower-cased ids of the installed programs winget can match to its own
/// source. `winget export` writes them as JSON, which is not cut off or
/// translated the way the `winget list` table is.
pub fn winget_installed() -> Result<Vec<String>, String> {
    let exe = winget_exe()?;
    let dir = crate::user_config_dir().ok_or("couldn't find your settings folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("winget-installed-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let out = super::clean_command(exe)
        .arg("export")
        .arg("-o")
        .arg(&file)
        .args(["--source", "winget", "--accept-source-agreements", "--disable-interactivity"])
        .output()
        .map_err(|e| format!("couldn't start winget: {e}"))?;
    // winget warns (and may exit non-zero) about programs it can't match;
    // the file is still complete for the ones it can.
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    match text {
        Ok(t) => crate::debloat::winget_ids_from_export(&t),
        Err(_) => {
            let msg = String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).trim().to_string();
            Err(if msg.is_empty() { "winget didn't list the installed programs".into() } else { msg })
        }
    }
}
