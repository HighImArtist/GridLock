//! Installed Store (Appx) packages for the DeBloater (read-only).

use std::collections::HashSet;

/// Lower-cased names of every Appx package installed for this user.
pub fn appx_names() -> Result<HashSet<String>, String> {
    let (out, err, ok) = super::compat::ps("$ErrorActionPreference='SilentlyContinue'; Get-AppxPackage | ForEach-Object { $_.Name }");
    if !ok && out.is_empty() {
        return Err(if err.is_empty() { "couldn't list installed apps".into() } else { err });
    }
    Ok(out.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect())
}
