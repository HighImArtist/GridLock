// Native NVIDIA GPU telemetry via NVML (nvml.dll). Replaces the per-tick
// nvidia-smi process spawns the metrics emitter used to do: NVML is loaded ONCE
// from System32 (LOAD_LIBRARY_SEARCH_SYSTEM32 — never the cwd or PATH, so a
// planted nvml.dll can't hijack us) with a fallback to the legacy NVSMI install
// path, and a persistent device handle is held for the process lifetime. Each
// read is a microsecond-cheap native call instead of a ~100-300ms child process.
//
// When NVML is unavailable (no driver, or a non-NVIDIA box) we fall back to a
// SINGLE batched nvidia-smi query — and only when the GPU is actually NVIDIA, so
// AMD / GPU-less machines spawn nothing at all.
#![allow(non_snake_case)]

use crate::util::{detect_gpu, nvidia_smi};
use once_cell::sync::Lazy;
use std::ffi::c_void;
use std::sync::Mutex;

// NVML C ABI. nvmlDevice_t is an opaque handle; every call returns nvmlReturn_t
// (0 == NVML_SUCCESS). On Windows x64 "C" and "system" are the same convention.
type NvmlDevice = *mut c_void;
type FnInit = unsafe extern "C" fn() -> i32;
type FnHandleByIndex = unsafe extern "C" fn(u32, *mut NvmlDevice) -> i32;
type FnTemp = unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> i32;
type FnUtil = unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> i32;
type FnClock = unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> i32;
type FnPower = unsafe extern "C" fn(NvmlDevice, *mut u32) -> i32;
type FnThrottle = unsafe extern "C" fn(NvmlDevice, *mut u64) -> i32;

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

struct Nvml {
    device: NvmlDevice,
    temp: FnTemp,
    util: FnUtil,
    clock: FnClock,
    power: Option<FnPower>, // absent on very old drivers
    throttle: Option<FnThrottle>, // current clocks throttle reasons (bitmask)
}
// NVML is internally thread-safe and the device handle is process-global; we
// additionally serialize all access behind the Mutex below. Raw pointers aren't
// Send by default, so assert it for this read-only handle.
unsafe impl Send for Nvml {}

#[derive(Clone, Copy, Default, serde::Serialize)]
pub struct GpuTelemetry {
    pub temp_c: u32,
    pub usage_pct: u32,
    pub core_clock_mhz: u32,
    pub mem_clock_mhz: u32,
    pub power_w: u32,
}

// Initialized once, lazily, on first read. None means "fall back to nvidia-smi".
static NVML: Lazy<Mutex<Option<Nvml>>> = Lazy::new(|| Mutex::new(init_nvml()));

#[cfg(target_os = "windows")]
fn init_nvml() -> Option<Nvml> {
    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    unsafe {
        // Modern drivers place nvml.dll in System32 — search ONLY trusted system
        // dirs to defeat DLL planting in the working directory / PATH.
        let sys_name = wide("nvml.dll");
        let mut module =
            LoadLibraryExW(PCWSTR(sys_name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok();
        if module.is_none() {
            // Legacy driver layout: an explicit absolute path (no search at all).
            let legacy = wide("C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll");
            module =
                LoadLibraryExW(PCWSTR(legacy.as_ptr()), None, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS).ok();
        }
        let module = module?;
        let get = |sym: &[u8]| GetProcAddress(module, PCSTR(sym.as_ptr()));

        let init: FnInit = std::mem::transmute(get(b"nvmlInit_v2\0")?);
        if init() != 0 {
            return None;
        }
        let handle_by_index: FnHandleByIndex =
            std::mem::transmute(get(b"nvmlDeviceGetHandleByIndex_v2\0")?);
        let temp: FnTemp = std::mem::transmute(get(b"nvmlDeviceGetTemperature\0")?);
        let util: FnUtil = std::mem::transmute(get(b"nvmlDeviceGetUtilizationRates\0")?);
        let clock: FnClock = std::mem::transmute(get(b"nvmlDeviceGetClockInfo\0")?);
        let power: Option<FnPower> =
            get(b"nvmlDeviceGetPowerUsage\0").map(|p| std::mem::transmute::<_, FnPower>(p));
        let throttle: Option<FnThrottle> = get(b"nvmlDeviceGetCurrentClocksThrottleReasons\0")
            .map(|p| std::mem::transmute::<_, FnThrottle>(p));

        let mut device: NvmlDevice = std::ptr::null_mut();
        if handle_by_index(0, &mut device) != 0 {
            return None;
        }
        Some(Nvml {
            device,
            temp,
            util,
            clock,
            power,
            throttle,
        })
    }
}

#[cfg(not(target_os = "windows"))]
fn init_nvml() -> Option<Nvml> {
    None
}

/// Read a full GPU telemetry snapshot. NVML-native when available (no process
/// spawn); otherwise a single batched nvidia-smi query, but only on NVIDIA GPUs.
pub fn sample() -> GpuTelemetry {
    if let Some(t) = sample_nvml() {
        return t;
    }
    sample_nvidia_smi()
}

fn sample_nvml() -> Option<GpuTelemetry> {
    let guard = NVML.lock().unwrap();
    let n = guard.as_ref()?;
    let mut out = GpuTelemetry::default();
    unsafe {
        let mut v = 0u32;
        if (n.temp)(n.device, 0 /* NVML_TEMPERATURE_GPU */, &mut v) == 0 {
            out.temp_c = v;
        }
        let mut u = NvmlUtilization { gpu: 0, memory: 0 };
        if (n.util)(n.device, &mut u) == 0 {
            out.usage_pct = u.gpu;
        }
        let mut c = 0u32;
        if (n.clock)(n.device, 0 /* NVML_CLOCK_GRAPHICS */, &mut c) == 0 {
            out.core_clock_mhz = c;
        }
        let mut m = 0u32;
        if (n.clock)(n.device, 2 /* NVML_CLOCK_MEM */, &mut m) == 0 {
            out.mem_clock_mhz = m;
        }
        if let Some(power) = n.power {
            let mut p = 0u32;
            if power(n.device, &mut p) == 0 {
                out.power_w = p / 1000; // milliwatts → watts
            }
        }
    }
    Some(out)
}

/// Current GPU clock-throttle reasons as the NVML bitmask
/// (nvmlClocksThrottleReason*), or None when NVML / the symbol is unavailable
/// (old driver, non-NVIDIA box). Native, no process spawn.
pub fn throttle_reasons() -> Option<u64> {
    let guard = NVML.lock().ok()?;
    let n = guard.as_ref()?;
    let throttle = n.throttle?;
    unsafe {
        let mut bits = 0u64;
        if throttle(n.device, &mut bits) == 0 {
            return Some(bits);
        }
    }
    None
}

// Fallback for NVIDIA boxes where NVML failed to load: ONE batched query rather
// than the old two-spawns-per-tick. Returns all-zero (and spawns nothing) when
// the primary GPU isn't NVIDIA.
fn sample_nvidia_smi() -> GpuTelemetry {
    let (gpu, _) = detect_gpu();
    if !gpu.to_uppercase().contains("NVIDIA") {
        return GpuTelemetry::default();
    }
    let mut out = GpuTelemetry::default();
    let raw = nvidia_smi(
        "--query-gpu=temperature.gpu,utilization.gpu,clocks.gr,clocks.mem,power.draw \
         --format=csv,noheader,nounits",
    );
    if let Some(line) = raw.as_deref().and_then(|s| s.lines().next()) {
        let f: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        // Each field may carry a fractional part (e.g. power "120.50"); take the
        // integer portion and strip any stray unit suffix before parsing.
        let num = |i: usize| -> u32 {
            f.get(i)
                .map(|s| s.split('.').next().unwrap_or(s))
                .map(|s| s.replace('%', ""))
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(0)
        };
        out.temp_c = num(0);
        out.usage_pct = num(1);
        out.core_clock_mhz = num(2);
        out.mem_clock_mhz = num(3);
        out.power_w = num(4);
    }
    out
}
