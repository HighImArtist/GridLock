// Shared shapes for Rust command results and pushed events.

export interface HardwareInfo {
  cpu: string;
  cores: number;
  gpu: string;
  gpu_vram: number;
  gpu_driver: string;
  ram: string;
  os: string;
}

// Payload of the backend `metrics` event (pushed ~every 500ms).
export interface MetricsPayload {
  cpu: number;
  ram: number;
  disk: number;
  uptime: string;
  gpu_temp: number;
  gpu_usage: number;
  gpu_core_clock?: number;
  gpu_mem_clock?: number;
  gpu_power?: number;
}

// A grouped process row (Task-Manager style) with optional folded children.
export interface ProcRow {
  name: string;
  pid: number;
  count: number;
  cpu: number;
  ram: number;
  status: string;
  priority: string;
  children: ProcRow[];
}

// Result of the backend `scan_security` command.
export interface SecurityScan {
  score: number;
  issues: string[];
  defender: boolean;
  firewall: boolean;
  smb1: boolean;
  uac: boolean;
}

// Result of the backend `get_security_status` command — live Windows Security
// posture. `ok: false` carries an `error` instead of the fields below.
export interface SecurityStatus {
  ok: boolean;
  error?: string;
  realtime: boolean;
  antivirus: boolean;
  antispyware: boolean;
  nis: boolean;
  tamper: boolean;
  sig_age: number;
  sig_version: string;
  quick_scan_age: number;
  full_scan_age: number;
  fw_domain: boolean;
  fw_private: boolean;
  fw_public: boolean;
  memory_integrity: boolean;
  uac: boolean;
  threats: string;
  threat_count: number;
}

// Result of the backend `defender_scan` command.
export interface DefenderScan {
  ok: boolean;
  error?: string;
  msg?: string;
  scan_type?: string;
  threats: string[];
  threat_count: number;
  clean: boolean;
}

// Result of the backend `scan_url` blind-proxy command (key stays in Rust).
export interface UrlScan {
  ok: boolean;
  status: 'completed' | 'queued' | 'rate_limited' | 'error' | 'unavailable';
  url?: string;
  verdict?: 'CLEAN' | 'SUSPICIOUS' | 'MALICIOUS';
  malicious?: number;
  suspicious?: number;
  harmless?: number;
  undetected?: number;
  error?: string;
}

// Result of the backend `scan_file` command (hash + signature + entropy + VT).
export interface FileScan {
  ok: boolean;
  error?: string;
  path?: string;
  size?: number;
  sha256?: string;
  signature?: string;
  signer?: string;
  signed?: boolean;
  trusted_signer?: boolean;
  whitelisted?: boolean;
  entropy?: number;
  is_pe?: boolean;
  risk?: number;
  risk_label?: 'LOW' | 'MEDIUM' | 'HIGH';
  vt_status?: 'found' | 'unknown' | 'rate_limited' | 'unavailable';
  vt_malicious?: number;
  vt_total?: number;
  findings?: string[];
}

// Result of `start_interceptor` / `stop_interceptor` / `interceptor_status`.
export interface InterceptorState {
  ok?: boolean;
  running: boolean;
  error?: string;
  watching?: string[];
  dirs?: string[];
}

// Payload of the backend `security_event` push (interceptor verdicts etc.).
export interface SecurityEventPayload {
  action: string;
  detail: string;
  level: 'info' | 'ok' | 'warn' | 'danger';
}

// Result of `vpn_killswitch` / `killswitch_status` — real WFP filters in a
// dynamic BFE session (auto-removed if GridLock exits, even on crash).
export interface KillswitchStatus {
  ok?: boolean;
  armed: boolean;
  tunnel_found?: boolean;
  tunnel_count?: number;
  endpoints?: string[];
  error?: string;
}

// Result of `policy_guard_status` / `policy_guard_arm` / `policy_guard_disarm`.
export interface PolicyGuardStatus {
  ok: boolean;
  deployed: boolean;
  mode?: 'audit' | 'enforce' | 'none';
  reboot_pending?: boolean;
  error?: string;
  msg?: string;
}

// Results of the Malwarebytes integration (`mb_status` / `mb_detections` /
// `mb_launch_scan`) — layered AV alongside the EXE Interceptor.
export interface MbStatus {
  ok: boolean;
  installed?: boolean;
  version?: string;
  service_running?: boolean;
  msg?: string;
  error?: string;
}
export interface MbDetection {
  name: string;
  path?: string;
  when?: string;
}
export interface MbDetections {
  ok: boolean;
  error?: string;
  quarantine_count?: number;
  scans_parsed?: number;
  detections?: MbDetection[];
}

// Result of `nvidia_info` — driver + GPU inventory for the NVIDIA tab.
export interface NvidiaInfo {
  ok: boolean;
  error?: string;
  gpus?: { name: string; vram: number }[];
  driver?: string;
  hags?: boolean;
  game_mode?: boolean;
}

// NVAPI-backed NVIDIA Control Panel 3D settings (real driver-profile values).
export interface NvcplOption {
  label: string;
  value: number;
  perf: boolean;
}
export interface NvcplSetting {
  id: number;
  name: string;
  desc: string;
  perf_label: string;
  ogl_only?: boolean;
  current: number | null;
  options: NvcplOption[];
}
export interface NvcplResult {
  ok: boolean;
  error?: string;
  settings?: NvcplSetting[];
}

// OC Suite — hardware-derived safe profiles, live telemetry, fan control.
export interface GpuTelemetry {
  ok: boolean;
  temp: number | null;
  fan: number | null;
  core_clock: number | null;
  mem_clock: number | null;
  power: number | null;
  util: number | null;
}
export interface OcProfile {
  id: string;
  name: string;
  desc: string;
  core_offset: number;
  mem_offset: number;
  power_limit: number;
}
export interface OcProfilesResult {
  ok: boolean;
  error?: string;
  gpu_name?: string;
  gpu_vram?: number;
  power_limit_min?: number;
  power_limit_max?: number;
  core_clock_max?: number;
  mem_clock_max?: number;
  profiles?: OcProfile[];
}
export interface OcApplyResult {
  ok: boolean;
  applied?: string[];
  clamped?: boolean;
  error?: string;
  msg?: string;
}
export interface FanInfo {
  ok: boolean;
  supported: boolean;
  coolers?: number;
  level?: number;
  manual?: boolean;
  error?: string;
}

// Display & Monitors — native Win32 display control results.
export interface DisplayMode {
  w: number;
  h: number;
  hz: number;
}
export interface DisplayInfo {
  device: string;
  name: string;
  primary: boolean;
  width: number;
  height: number;
  hz: number;
  x: number;
  y: number;
  modes: DisplayMode[];
  hdr_supported: boolean;
  hdr_enabled: boolean;
}
export interface DisplayListResult {
  ok: boolean;
  error?: string;
  displays?: DisplayInfo[];
}
export interface DisplayActionResult {
  ok: boolean;
  msg?: string;
  error?: string;
  /** display_set_mode: applied temporarily; keep via display_confirm_mode. */
  pending?: boolean;
  confirm_secs?: number;
}

// Host capability snapshot (`host_capabilities`, native — capability.rs). One
// source of truth for "what is this machine?" so inapplicable levers HIDE
// instead of failing (P2). Hardware is fixed for the process lifetime, so the
// frontend fetches this once and caches it (see capabilities.ts).
export interface CapGpu {
  vendor: 'NVIDIA' | 'AMD' | 'Intel' | 'Other';
  name: string;
  instance: string;
  is_dgpu: boolean;
}
export interface Capabilities {
  ok: boolean;
  cpu_name: string;
  cpu_is_amd: boolean;
  /** 3D V-Cache layout from the CPU name (amd.rs x3d_kind). dual_ccd = 7900X3D/7950X3D/9900X3D/9950X3D (+HX3D laptops). */
  cpu_x3d?: X3dKind;
  /** AMD driver class key + current ULPS state; null when the driver doesn't expose EnableUlps (lever hides). */
  amd_ulps: { key: string; enabled: boolean } | null;
  gpu_count: number;
  has_nvidia: boolean;
  has_amd: boolean;
  has_intel: boolean;
  has_dgpu: boolean;
  has_igpu: boolean;
  hybrid_graphics: boolean;
  nvme_present: boolean;
  boot_disk: { number: number; instance: string } | null;
  gpus: CapGpu[];
}

// ── AMD Optimizer (amd.rs) ───────────────────────────────────
export type X3dKind = 'none' | 'single_ccd' | 'dual_ccd' | 'dual_cache';

export interface AmdPowerIssue {
  id: 'boost' | 'idle' | 'balanced' | 'parking';
  severity: 'bad' | 'warn';
  title: string;
  detail: string;
}
export interface AmdPowerHealth {
  ok: boolean;
  error?: string;
  scheme_guid?: string;
  scheme_name?: string;
  scheme_class?: 'balanced' | 'high' | 'ultimate' | 'ryzen' | 'other';
  cpmincores?: number | null;
  cpmincores_default?: number | null;
  boost_mode?: number | null;
  idle_disabled?: boolean | null;
  issues?: AmdPowerIssue[];
}
export interface AmdVcacheCheck {
  id: 'device' | 'service' | 'plan' | 'parking' | 'gamemode' | 'gamebar' | 'chipset';
  label: string;
  /** null = couldn't tell */
  ok: boolean | null;
  value: string | null;
  fix: string | null;
}
export interface AmdVcacheApp {
  key_name: string;
  ends_with: string | null;
  type: number | null;
  /** created by GridLock (only these can be removed here) */
  gridlock: boolean;
}
export interface AmdVcache {
  device_present: boolean;
  service: string;
  driver: string;
  game_mode: boolean;
  game_bar_version: string | null;
  prefs_available: boolean;
  /** 0 = prefer frequency CCD (AMD default), 1 = prefer cache CCD; null = not set */
  default_type: number | null;
  apps: AmdVcacheApp[];
  checks: AmdVcacheCheck[];
}
export interface AmdCpuStatus {
  ok: boolean;
  cpu_name: string;
  x3d: X3dKind;
  zen: number | null;
  elevated: boolean;
  chipset_version: string | null;
  power: AmdPowerHealth;
  vcache: AmdVcache | null;
}
export interface AmdChecks {
  ok: boolean;
  cpu_name: string;
  zen: number | null;
  os_build: number;
  os_ubr: number;
  branch_fix: 'present' | 'missing' | 'win10' | 'not_applicable';
  memory: { modules: { type: number; rated: number; configured: number }[]; verdict: 'likely_off' | 'on' | 'ok' | 'unknown' };
  hvci: 'running' | 'configured' | 'off' | 'unknown';
  chipset_version: string | null;
  bcd: { readable: boolean; needs_admin?: boolean; error?: string; elements?: { element: string; value: string }[] };
  elevated: boolean;
}
export interface AmdGpuStatus {
  ok: boolean;
  gpus: { name: string; vendor: string; largest_bar_mib: number | null; rebar: 'on' | 'off' | 'unknown' }[];
  radeon_software: boolean;
}
export interface AmdActionResult {
  ok: boolean;
  msg?: string;
  error?: string;
  needs_admin?: boolean;
  x3d_blocked?: boolean;
  reboot?: boolean;
  apps?: AmdVcacheApp[];
  default_type?: number | null;
  steps?: { step: string; ok: boolean; msg: string; needs_admin?: boolean }[];
  game_bar_missing?: boolean;
}
