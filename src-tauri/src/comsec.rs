// Native Defender + firewall status via COM, replacing the Get-MpComputerStatus /
// Get-NetFirewallProfile PowerShell spawns. Defender comes from WMI
// (ROOT\Microsoft\Windows\Defender → MSFT_MpComputerStatus / MSFT_MpThreat); the
// live firewall-profile state comes from INetFwPolicy2. Every probe returns an
// Option and the callers fall back to the existing PowerShell path when COM is
// unavailable, so security status can never silently break.
#![allow(non_snake_case)]

use serde_json::{Map, Value};
use windows::core::{BSTR, GUID, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VariantClear, VARIANT};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY,
};

// RAII guard: CoInitializeEx on construction, CoUninitialize on drop — but ONLY
// when we actually initialized this thread (RPC_E_CHANGED_MODE means COM was
// already up in another mode; we proceed without owning teardown).
struct ComGuard {
    owned: bool,
}
impl ComGuard {
    fn new() -> Self {
        // SAFETY: CoInitializeEx is the documented entry point; the returned
        // HRESULT distinguishes "we initialized" (S_OK) from "already up".
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        ComGuard { owned: hr.is_ok() }
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// Pull a VARIANT into a JSON scalar, covering exactly the types the Defender WMI
// classes return: VT_BOOL, VT_I4/VT_UI4 (and the wider ints, defensively), and
// VT_BSTR. Anything else becomes null. Union access mirrors the OAIdl layout.
fn variant_to_json(v: &VARIANT) -> Value {
    const VT_NULL: u16 = 1;
    const VT_I2: u16 = 2;
    const VT_I4: u16 = 3;
    const VT_BSTR: u16 = 8;
    const VT_BOOL: u16 = 11;
    const VT_I1: u16 = 16;
    const VT_UI1: u16 = 17;
    const VT_UI2: u16 = 18;
    const VT_UI4: u16 = 19;
    const VT_I8: u16 = 20;
    const VT_UI8: u16 = 21;
    const VT_INT: u16 = 22;
    const VT_UINT: u16 = 23;
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        let a = &inner.Anonymous;
        match inner.vt.0 {
            VT_BOOL => Value::Bool(a.boolVal != windows::Win32::Foundation::VARIANT_BOOL(0)),
            VT_I2 => Value::from(a.iVal as i64),
            VT_I4 | VT_INT => Value::from(a.lVal as i64),
            VT_I1 => Value::from(a.bVal as i8 as i64),
            VT_UI1 => Value::from(a.bVal as i64),
            VT_UI2 => Value::from(a.uiVal as i64),
            VT_UI4 | VT_UINT => Value::from(a.ulVal as i64),
            VT_I8 => Value::from(a.llVal),
            VT_UI8 => Value::from(a.ullVal),
            VT_BSTR => Value::String((*a.bstrVal).to_string()),
            VT_NULL => Value::Null,
            _ => Value::Null,
        }
    }
}

// Run a WQL query in `namespace` and return the requested properties of every
// row. None on any COM failure → caller falls back to PowerShell.
fn wmi_query(namespace: &str, wql: &str, props: &[&str]) -> Option<Vec<Map<String, Value>>> {
    let _com = ComGuard::new();
    unsafe {
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let services = locator
            .ConnectServer(
                &BSTR::from(namespace),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .ok()?;
        // Authenticate the proxy so the WMI provider accepts our calls.
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;

        let enumerator = services
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;

        let mut rows: Vec<Map<String, Value>> = Vec::new();
        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            // -1 == WBEM_INFINITE.
            let _ = enumerator.Next(-1, &mut objs, &mut returned);
            if returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else { break };
            let mut row = Map::new();
            for &p in props {
                let mut var = VARIANT::default();
                let name = wide(p);
                if obj
                    .Get(PCWSTR(name.as_ptr()), 0, &mut var, None, None)
                    .is_ok()
                {
                    row.insert(p.to_string(), variant_to_json(&var));
                }
                // windows-rs VARIANT has no Drop: free the BSTR/array it owns,
                // or every status poll leaks.
                let _ = VariantClear(&mut var);
            }
            rows.push(row);
        }
        Some(rows)
    }
}

/// MSFT_MpComputerStatus as a JSON object (single row), or None if WMI is
/// unavailable. Property names match the PowerShell Get-MpComputerStatus fields.
pub fn defender_status() -> Option<Map<String, Value>> {
    let props = [
        "RealTimeProtectionEnabled",
        "AntivirusEnabled",
        "AntispywareEnabled",
        "NISEnabled",
        "IsTamperProtected",
        "AntivirusSignatureAge",
        "AntivirusSignatureVersion",
        "QuickScanAge",
        "FullScanAge",
    ];
    let rows = wmi_query(
        "ROOT\\Microsoft\\Windows\\Defender",
        "SELECT * FROM MSFT_MpComputerStatus",
        &props,
    )?;
    rows.into_iter().next()
}

/// The five most-recent Defender threat names (newest first), or None if WMI is
/// unavailable. Detection times live on MSFT_MpThreatDetection and names on
/// MSFT_MpThreat, so the two are joined on ThreatID. WQL has no ORDER BY, so
/// the fixed-width CIM datetime strings are sorted in Rust.
pub fn defender_threats() -> Option<Vec<String>> {
    let ns = "ROOT\\Microsoft\\Windows\\Defender";
    let id_of = |m: &Map<String, Value>| m.get("ThreatID").map(|v| v.to_string().trim_matches('"').to_string());
    let names: std::collections::HashMap<String, String> = wmi_query(
        ns,
        "SELECT ThreatID, ThreatName FROM MSFT_MpThreat",
        &["ThreatID", "ThreatName"],
    )?
    .into_iter()
    .filter_map(|m| Some((id_of(&m)?, m.get("ThreatName")?.as_str()?.to_string())))
    .collect();
    let mut rows = wmi_query(
        ns,
        "SELECT ThreatID, InitialDetectionTime FROM MSFT_MpThreatDetection",
        &["ThreatID", "InitialDetectionTime"],
    )?;
    rows.sort_by(|a, b| {
        let key = |m: &Map<String, Value>| {
            m.get("InitialDetectionTime")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        key(b).cmp(&key(a)) // descending (newest first)
    });
    let mut seen = std::collections::HashSet::new();
    Some(
        rows.into_iter()
            .filter_map(|m| names.get(&id_of(&m)?).cloned())
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .take(5)
            .collect(),
    )
}

/// Live firewall-profile state via INetFwPolicy2 → (domain, private, public).
/// None if the firewall COM object can't be created.
pub fn firewall_profiles() -> Option<(bool, bool, bool)> {
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC,
    };
    // CLSID_NetFwPolicy2 — not exported as a constant by windows-rs.
    const CLSID_NET_FW_POLICY2: GUID = GUID::from_u128(0xE2B3C97F_6AE1_41AC_817A_F6F92166D7DD);
    let _com = ComGuard::new();
    unsafe {
        let policy: INetFwPolicy2 =
            CoCreateInstance(&CLSID_NET_FW_POLICY2, None, CLSCTX_INPROC_SERVER).ok()?;
        let enabled = |p| policy.get_FirewallEnabled(p).map(|b| b.as_bool());
        Some((
            enabled(NET_FW_PROFILE2_DOMAIN).ok()?,
            enabled(NET_FW_PROFILE2_PRIVATE).ok()?,
            enabled(NET_FW_PROFILE2_PUBLIC).ok()?,
        ))
    }
}
