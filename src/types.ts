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

// Result of `vault_set_key` / `vault_key_status` / `vault_delete_key`.
// The key itself never crosses IPC — only presence + a masked hint.
export interface VaultStatus {
  ok: boolean;
  present?: boolean;
  hint?: string;
  error?: string;
}

// Result of the blind `ai_chat` proxy (vaulted key attached Rust-side).
export interface AiChatResult {
  ok: boolean;
  status: 'completed' | 'no_key' | 'bad_key' | 'rate_limited' | 'error';
  text?: string;
  model?: string;
  error?: string;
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

// Result of `nvidia_info` — driver + GPU inventory for the NVIDIA tab.
export interface NvidiaInfo {
  ok: boolean;
  error?: string;
  gpus?: { name: string; vram: number }[];
  driver?: string;
  hags?: boolean;
  game_mode?: boolean;
}

// Contract every panel component implements.
export interface PanelComponent {
  init(viewport: HTMLElement): void | Promise<void>;
  dispose?(): void;
}
