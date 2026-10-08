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

// One layered verdict from the backend (verdict.rs) — returned by `scan_file`
// and carried by the interceptor's `intercept_verdict` event.
export type VerdictLevel = 'clean' | 'caution' | 'suspicious' | 'malicious';
export interface VerdictReason { tone: 'bad' | 'warn' | 'good' | 'info'; text: string }
export type EngineResult =
  | { state: 'clean' }
  | { state: 'detected'; threats: string[] }
  | { state: 'unavailable'; error: string }
  | { state: 'skipped' };
export interface FileVerdict {
  ok: boolean;
  error?: string;
  level: VerdictLevel;
  score: number;
  headline: string;
  reasons: VerdictReason[];
  path: string;
  name: string;
  kind: string;
  size: number;
  sha256: string;
  entropy: number;
  signature: string;
  signer: string;
  signed: boolean;
  trusted_signer: boolean;
  defender: EngineResult;
  amsi: EngineResult;
  motw: { zone: number; host_url?: string | null; referrer_url?: string | null } | null;
  internet: boolean;
  vt_status: 'found' | 'unknown' | 'rate_limited' | 'unavailable';
  vt_malicious: number;
  vt_total: number;
  pe: { dll: boolean; dotnet: boolean; sections: string[]; packer?: string | null } | null;
  archive: { entries: number; runnable: number; encrypted: number; encrypted_runnable: number; flagged: string[]; nested: number } | null;
}
export type FileScan = FileVerdict | { ok: false; error: string };

/** Payload of the interceptor's `intercept_verdict` event. */
export interface InterceptVerdict {
  verdict: FileVerdict;
  outcome: 'kept' | 'quarantined' | 'removed_by_defender' | 'quarantine_failed';
  /** Quarantine id when quarantined; the error text when that failed. */
  detail: string | null;
}

export interface InterceptConfig { quarantine_malicious: boolean; quarantine_suspicious: boolean }

export interface QuarantineItem {
  id: string;
  name: string;
  original_path: string;
  sha256: string;
  size: number;
  level: string;
  reason: string;
  when: number;
}

export interface Booster {
  id: string;
  group: string;
  name: string;
  desc: string;
  caveat: string;
  recommended: boolean;
  on: boolean;
  reversible: boolean;
}
export interface BoosterState {
  ok: boolean;
  error?: string;
  elevated?: boolean;
  boosters?: Booster[];
  mode?: string;
  realtime?: boolean;
  tamper?: boolean;
  engine_ok?: boolean;
  signature_age_days?: number;
  smart_app_control?: 'on' | 'evaluation' | 'off' | 'unsupported';
  smartscreen?: string;
  edition?: string;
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
  /** Outer-tunnel addresses the live filters permit (empty while disarmed). */
  endpoints?: string[];
  /** Per configured endpoint: where its permitted addresses came from. */
  endpoint_hosts?: KillswitchEndpoint[];
  /** Hostnames whose fresh DNS lookup failed while armed, so the
   *  last-known-good addresses were used instead. */
  snapshot_used?: string[];
  /** Non-fatal caveat about the armed filter set. */
  warning?: string | null;
  /** Arm refused: one line per endpoint that couldn't be parsed or resolved. */
  endpoint_errors?: string[];
  /** Folder holding the imported .conf files (set with endpoint_errors). */
  config_dir?: string;
  error?: string;
}

export interface KillswitchEndpoint {
  endpoint: string;
  source: 'literal' | 'dns' | 'snapshot';
  addrs: string[];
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

// Network & Latency (`latency_*`, latency.rs). Bufferbloat test against
// Cloudflare's public speed-test endpoints + connection detection. Results are
// versioned (`schema`): anything saved without schema ≥ 2 is legacy evidence,
// shown for history but never graded or used to size a change. Fields that
// older builds didn't write are optional so those results still load.
export interface LatencyPhaseStats {
  /** Every schedule slot: answered + lost + errors + skipped. */
  scheduled?: number;
  /** Latency observations: answered + lost (a lost probe is only "≥ 1 s"). */
  samples: number;
  answered?: number;
  /** Timed out (no answer within 1 s): RTT unknown. */
  lost: number;
  /** Failed immediately (refused/unreachable); not latency, not loss. */
  errors?: number;
  /** Schedule slots skipped because too many probes were in flight. */
  skipped?: number;
  /** samples / scheduled. */
  coverage?: number;
  loss_pct: number;
  /** Include lost probes as "≥ 1 s"; `at_least` flags a figure that rests on them. */
  p50: number | null;
  p90: number | null;
  /** Legacy results only: never computed from ~100 probes any more. */
  p99?: number | null;
  max?: number | null;
  at_least?: { p50: boolean; p90: boolean; max: boolean };
  /** Answered probes only. */
  min: number | null;
  mean: number | null;
  jitter: number | null;
  /** Samples above idle median + 50 ms (lost probes count). */
  spikes?: number;
}
export type LatencyPhaseName = 'idle' | 'download' | 'cooldown' | 'upload';
export interface LatencyPhaseMark { name: LatencyPhaseName; start_ms: number; measure_ms: number; end_ms: number }
export type LatencyBottleneck = 'none' | 'router' | 'lan' | 'both' | 'unknown';
/** delay = a queue was measured; low_at_load = A/A+ at the speed reached (not proof the line was full); provisional = A/A+ with doubts. */
export type LatencyVerdict = 'incomplete' | 'delay' | 'low_at_load' | 'provisional';
export interface LatencyDirLoad {
  ran: boolean;
  /** The measurement is usable (GridLock's own transfer ran through the window, enough probes). Not a saturation claim. */
  valid: boolean;
  /** Why it can't be graded (empty when valid). */
  reasons: string[];
  /** Why the load may not have filled the line. */
  doubts?: string[];
  /** Context: other traffic, sources, cap. */
  notes: string[];
  stop: string;
  measured_ms: number;
  /** Schema 2: GridLock's own goodput. Legacy: may be adapter-wide traffic. */
  mbps: number | null;
  mbps_source: 'app' | 'app+adapter' | 'interface' | null;
  iface_mbps: number | null;
  other_mbps?: number | null;
  app_mbps?: number | null;
  window_bytes: number;
  active_secs?: number;
  total_secs?: number;
  app_bytes: number;
  errors: number;
  last_error: string | null;
  http_status: number | null;
  still_climbing: boolean;
}
export interface LatencyPath {
  if_index: number | null;
  adapter: string | null;
  adapter_desc: string | null;
  medium: 'wifi' | 'ethernet' | 'tunnel' | 'other' | null;
  band: string | null;
  /** A VPN/tunnel adapter carried the route to the test server. */
  vpn: boolean;
}
/** [t_ms (probe start), rtt_ms | null, kind]. Legacy results have no kind (null = lost) and omit errors/skips. */
export type LatencyTimelinePoint = [number, number | null] | [number, number | null, 'ok' | 'lost' | 'error' | 'skipped'];
export interface LatencyResult {
  schema?: number;
  ok: boolean;
  error?: string;
  busy?: boolean;
  cancelled?: boolean;
  finished_at: number;
  duration_ms: number;
  server: string;
  server_ip: string;
  colo: string | null;
  /** Next hop of the route to the test address. */
  gateway: string | null;
  path?: LatencyPath;
  idle: LatencyPhaseStats;
  download: LatencyPhaseStats;
  upload: LatencyPhaseStats;
  gw_idle: LatencyPhaseStats | null;
  gw_download: LatencyPhaseStats | null;
  gw_upload: LatencyPhaseStats | null;
  /** Schema 2: GridLock's own test goodput. Legacy: may include other adapter traffic. */
  down_mbps: number | null;
  up_mbps: number | null;
  down_load?: LatencyDirLoad;
  up_load?: LatencyDirLoad;
  idle_other_mbps?: [number, number] | null;
  /** Median added latency; null when that direction or the baseline isn't usable. */
  down_added_ms: number | null;
  up_added_ms: number | null;
  down_added_p90_ms: number | null;
  up_added_p90_ms: number | null;
  gw_down_added_ms?: number | null;
  gw_up_added_ms?: number | null;
  /** Gateway added latency for the direction the bottleneck verdict came from. */
  gw_added_ms: number | null;
  /** Median grade on Waveform's thresholds (not Waveform's method); null when incomplete. */
  grade: string | null;
  grade_p90?: string | null;
  grade_capped_by_loss: boolean;
  /** The grade rests on lost probes: the real grade is this or worse. */
  grade_is_bound?: boolean;
  grade_p90_is_bound?: boolean;
  verdict?: LatencyVerdict;
  load_doubts?: string[];
  incomplete?: boolean;
  incomplete_reasons?: string[];
  bottleneck: LatencyBottleneck;
  bottleneck_dir?: 'download' | 'upload' | null;
  bottleneck_note?: string | null;
  spike_threshold_ms?: number | null;
  /** Isolated 1–3-probe spikes outside a sustained rise (Wi-Fi scan pattern). */
  isolated_spikes?: number;
  bytes_down: number;
  bytes_up: number;
  timeline: LatencyTimelinePoint[];
  phases: LatencyPhaseMark[];
  warnings: string[];
}
export interface LatencyProgress {
  phase: LatencyPhaseName | 'done';
  elapsed_ms: number;
  phase_ms: number;
  phase_total_ms: number;
  rtt_ms: number | null;
  gw_ms: number | null;
  mbps: number | null;
}
export interface WlanIface {
  name: string;
  description: string;
  state: string;
  connected: boolean;
  radio_type: string | null;
  band: string | null;
  channel: number | null;
  signal_pct: number | null;
  rx_mbps: number | null;
  tx_mbps: number | null;
}
export interface LatencyDetect {
  ok: boolean;
  elevated: boolean;
  adapter: {
    name: string; desc: string; media: string; physical: string; ndis: number;
    link: string; driver: string; driver_date: string;
  } | null;
  gateway: string | null;
  rx_bps: number | null;
  tx_bps: number | null;
  autotuning: string | null;
  /** A Group Policy sets the effective auto-tuning level (GridLock can't change it). */
  autotuning_policy?: boolean | null;
  /** Level is disabled / highlyrestricted / restricted. */
  autotuning_capped?: boolean | null;
  /** GridLock holds a backup of the level from before it capped it. */
  autotuning_backup?: boolean;
  ecn: string | null;
  do_active: number | null;
  /** null = couldn't be read (usually needs admin). bps is per app. */
  qos: { count: number; bps: number | null; apps?: string[] } | null;
  /** The adapter the route to a public address uses (same lookup as the test). */
  route?: LatencyPath | null;
  /** Wi-Fi details only for the WLAN interface that IS the route adapter. */
  wifi: WlanIface | null;
  /** Some other WLAN interface is connected (not carrying the route). */
  other_wifi_connected?: boolean;
  wifi_blocked_by_location: boolean;
  wifi_power: { ac: number | null; dc: number | null };
  do_caps: { background_kbps: number | null; foreground_kbps: number | null };
  bulk_apps: string[];
  /** Exe names from the QoS list that are running now (what the throttle would cover). */
  qos_running?: string[];
}
export interface LatencyApplyResult { ok: boolean; msg?: string; error?: string; needs_admin?: boolean }
// ── Troubleshooter: Diagnose (diagnose.rs) and Drivers (drivers.rs) ──
export type Severity = 'ok' | 'warn' | 'danger';
/** A fix the health report offers. Every target is an allowlisted backend id. */
export type DiagFix =
  | { kind: 'repair'; target: string; label: string }
  | { kind: 'page'; page: string; label: string }
  | { kind: 'tab'; tab: 'drivers'; label: string }
  | { kind: 'mdsched'; label: string };
export interface DiagFinding {
  id: string;
  area: string;
  severity: Severity;
  title: string;
  detail: string;
  fix: DiagFix | null;
}
export interface DiagReport {
  ok: boolean;
  error?: string;
  elevated?: boolean;
  findings?: DiagFinding[];
  bugchecks?: { time: string; code: string | null; name: string | null }[];
  dumps?: { ok: boolean; items: { name: string; time: string; size: number }[] };
  crashes?: { app: string; crashes: number; hangs: number; last: string }[];
  boot?: string | null;
  uptime_s?: number | null;
  stability?: { value: number; time: string } | null;
}
export interface ActionResult { ok: boolean; needs_admin?: boolean; error?: string }

export type DriverCategory = 'gpu' | 'chipset' | 'network' | 'audio' | 'storage';
export interface DriverRow {
  category: DriverCategory;
  name: string;
  provider: string;
  version: string;
  date: string;
  inf: string;
  signed: boolean;
}
export interface ProblemDevice { name: string; class: string; code: number; present: boolean; meaning: string }
export interface DriverInventory {
  ok: boolean;
  error?: string;
  drivers?: DriverRow[];
  problems?: ProblemDevice[];
  gpus?: { name: string; vendor: 'nvidia' | 'amd' | 'intel' | null }[];
  vendor_tools?: { vendor: string; tool: string; url: string }[];
}
export interface DriverUpdate {
  id: string;
  title: string;
  version: string | null;
  driver_class: string;
  provider: string;
  manufacturer: string;
  model: string;
  date: string;
  size: number;
  downloaded: boolean;
}
export interface DriverSearch { ok: boolean; error?: string; updates?: DriverUpdate[]; result?: string }
/** `driver_install_progress` event payload. */
export interface DriverInstallProgress { stage: 'search' | 'download' | 'install'; msg?: string; index?: number; total?: number; title?: string }
export interface DriverInstallResult {
  id: string;
  title: string;
  stage: 'download' | 'install' | 'error';
  code: number;
  status: string;
  hresult: string;
  reboot: boolean;
  error?: string | null;
  ok: boolean;
}
/** `driver_install_done` event payload. */
export interface DriverInstallDone { ok: boolean; results: DriverInstallResult[]; missing: string[]; reboot: boolean; error?: string | null }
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
