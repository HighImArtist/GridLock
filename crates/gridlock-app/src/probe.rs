//! `gridlock --probe`: everything the UI would show, as JSON, read-only.
//! Used to check detection on real hardware without opening a window.

use gridlock_platform::Platform;
use serde_json::{Value, json};

pub fn report(p: &Platform) -> Value {
    let gpus = p.gpus();
    let root = p.sys_root();
    let tweaks: Vec<Value> = p
        .catalog(&gpus)
        .iter()
        .map(|t| {
            let m = t.meta();
            json!({ "id": m.id, "tier": m.tier, "privilege": m.privilege, "detection": t.detect(p.io()) })
        })
        .collect();
    json!({
        "os": p.os_name(),
        "simulated": p.is_simulated(),
        "root": p.root(),
        "helper": p.helper_ready().err(),
        "gpus": gpus.iter().map(|g| json!({
            "info": g,
            "telemetry": gridlock_gpu::telemetry(&root, g),
            "capabilities": gridlock_gpu::capabilities(&root, g),
        })).collect::<Vec<_>>(),
        "tweaks": tweaks,
        "security": p.security_checks(),
        "gaming": p.gaming_checks(),
        "vpn": p.vpn_status(),
        "games": crate::data::query(p, "games"),
        "stores": {
            "admin": { "path": p.admin_store().path(), "entries": p.admin_store().list().map(|v| v.len()) },
            "user": { "path": p.user_store().path(), "entries": p.user_store().list().map(|v| v.len()) },
        },
    })
}
