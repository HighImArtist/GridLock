//! Installed Store (Appx) packages and the winget tool for the DeBloater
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
