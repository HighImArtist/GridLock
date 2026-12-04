//! Offline GPU names from the system's `pci.ids` database (hwdata), so an AMD
//! card shows as "Navi 32 [Radeon RX 7800 XT]" instead of a hex id.

use crate::SysRoot;
use std::fs::File;
use std::io::{BufRead, BufReader};

const DBS: [&str; 2] = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"];

pub fn lookup(root: &SysRoot, vendor: u16, device: u16) -> Option<String> {
    DBS.iter().find_map(|p| File::open(root.join(p)).ok()).and_then(|f| find(BufReader::new(f), vendor, device))
}

pub(crate) fn find(r: impl BufRead, vendor: u16, device: u16) -> Option<String> {
    let v = format!("{vendor:04x}");
    let d = format!("\t{device:04x}");
    let mut in_vendor = false;
    for line in r.lines().map_while(Result::ok) {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if in_vendor {
                return None; // past our vendor's block
            }
            in_vendor = line.starts_with(&v);
        } else if in_vendor && line.starts_with(&d) && !line.starts_with("\t\t") {
            return Some(line[d.len()..].trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_device_in_vendor_block() {
        let db = "# c\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t747e  Navi 32 [Radeon RX 7700 XT / 7800 XT]\n\t\t1002 0e3b  sub\n10de  NVIDIA Corporation\n\t747e  not this one\n";
        assert_eq!(find(db.as_bytes(), 0x1002, 0x747e).as_deref(), Some("Navi 32 [Radeon RX 7700 XT / 7800 XT]"));
        assert_eq!(find(db.as_bytes(), 0x1002, 0x1234), None);
    }
}
