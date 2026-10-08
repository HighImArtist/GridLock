// VPN Manager (v3). WireGuard tunnel control + the kernel-enforced WFP kill
// switch, plus server switching, latency ranking and live traffic.
//
// Backend commands: import_wg_config(raw,name) · vpn_connect(server) ·
// vpn_disconnect() · vpn_killswitch(enable) · killswitch_status() ·
// vpn_ping(host) · vpn_traffic(name).
//
// Each imported config is remembered in localStorage with its endpoint host (for
// pinging) and a user-entered location label. Configs are imported by pasting
// the .conf text — keys never leave the machine.
import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '../ipc';
import { useKillswitchStatus } from '../vpn';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';
import { addAudit } from '../ui/audit';
import { Modal } from '../components/Modal';
import { COUNTRIES, flagEmoji, countryName, deriveCountryCode } from '../ui/countries';
import type { KillswitchStatus } from '../types';
import { Switch } from '../components/Controls';
import { Plug, Unplug, RefreshCw, MapPin, Download, Globe, Info, ShieldCheck, Network, Ban, TriangleAlert } from 'lucide-react';

// `name` is the backend's CANONICAL tunnel name (also the .conf file and the
// adapter name); `label` is what the user typed. Two labels that canonicalise to
// the same name are the same tunnel.
interface VpnConfig { name: string; label?: string; host: string; location: string; country?: string }

// The country code for a config — explicit `country` if set, else best-effort
// derived from the free-text label (so pre-picker configs still show a flag).
const cfgCode = (c: VpnConfig): string => c.country || deriveCountryCode(c.location);

const CONFIGS_KEY = 'gl-vpn-configs-v2';
const CYCLED_KEY = 'gl-vpn-cycled';

// Which config GridLock itself last connected this session. `killswitch_status`
// only reports THAT a tunnel is up, not which one, so the UI names the server
// only when it knows (a tunnel brought up elsewhere shows as a generic one).
let connectedServer: string | null = null;

/** Mirrors main.rs `vpn_tunnel_name`: letters, digits, - and _, max 32. */
const canonicalTunnelName = (raw: string): string =>
  [...raw.trim()].filter((ch) => /[A-Za-z0-9_-]/.test(ch)).slice(0, 32).join('');

const labelOf = (c: VpnConfig) => c.label ?? c.name;

function loadConfigs(): VpnConfig[] {
  try {
    const raw = JSON.parse(localStorage.getItem(CONFIGS_KEY) || '[]');
    if (!Array.isArray(raw)) return [];
    // Older saves keyed records by the typed name; re-key by the canonical name
    // and collapse aliases (the later entry wins, as its file overwrote the other).
    const byName = new Map<string, VpnConfig>();
    for (const c of raw) {
      if (!c || typeof c.name !== 'string') continue;
      const name = canonicalTunnelName(c.name);
      if (!name) continue;
      byName.set(name, { ...c, name, label: typeof c.label === 'string' ? c.label : c.name });
    }
    return [...byName.values()];
  } catch { /* ignore */ }
  return [];
}
const saveConfigs = (list: VpnConfig[]) => { try { localStorage.setItem(CONFIGS_KEY, JSON.stringify(list)); } catch { /* best-effort */ } };

function parseEndpoint(raw: string): string {
  const m = /Endpoint\s*=\s*([^\s]+)/i.exec(raw);
  return m ? m[1].trim() : '';
}

function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  return `${(n / 1024 ** 3).toFixed(2)} GB`;
}

// Ping → state-tone class (meaningful colour only).
function pingTone(ms: number | undefined): string {
  if (ms == null) return 'hw-tone-dim';
  if (ms < 0) return 'hw-tone-bad';
  if (ms < 60) return 'hw-tone-ok';
  if (ms < 140) return 'hw-tone-warn';
  return 'hw-tone-bad';
}
const pingText = (ms: number | undefined) => (ms == null ? '…' : ms < 0 ? 'timeout' : `${ms} ms`);

export function VpnManager() {
  const [configs, setConfigs] = useState<VpnConfig[]>(loadConfigs());
  const [selected, setSelected] = useState<string>(configs[0]?.name ?? '');
  const [connected, setConnected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [canReconnect, setCanReconnect] = useState(() => { try { return localStorage.getItem(CYCLED_KEY) === '1'; } catch { return false; } });

  // Ping map (config name → ms) and traffic for the active tunnel.
  const [pings, setPings] = useState<Record<string, number>>({});
  const [pinging, setPinging] = useState(false);
  const [traffic, setTraffic] = useState<{ rx: number; tx: number } | null>(null);

  // Import form
  const [impName, setImpName] = useState('');
  const [impCountry, setImpCountry] = useState('');
  const [impLoc, setImpLoc] = useState('');
  const [impRaw, setImpRaw] = useState('');

  // "Change location" picker popup
  const [pickerOpen, setPickerOpen] = useState(false);

  // Kill switch / tunnel status — the shared store, so the titlebar pill and
  // Dashboard card update the moment this panel connects or disconnects.
  const { status: ks, refresh: refreshKs } = useKillswitchStatus();
  const [ksBusy, setKsBusy] = useState(false);
  // Last arm failure, kept on screen (a toast is too short-lived for a list of
  // endpoints that couldn't be resolved). Cleared by the next successful change.
  const [ksError, setKsError] = useState<{ msg: string; items: string[]; dir?: string } | null>(null);
  const armed = ks?.armed ?? false;
  const tunnelUp = ks?.tunnel_found ?? false;
  const tunnelKnown = ks !== undefined;
  useEffect(() => {
    setConnected(tunnelUp);
    if (tunnelKnown && !tunnelUp) connectedServer = null; // only forget on a real "no tunnel" read
  }, [tunnelUp, tunnelKnown]);
  // The server we know is carrying the tunnel (null when up but unidentified).
  const labelFor = (n: string | null) => { const c = configs.find((x) => x.name === n); return c ? labelOf(c) : (n ?? ''); };
  const activeName = connected && connectedServer && configs.some((c) => c.name === connectedServer) ? connectedServer : null;

  // Ping every server's endpoint and rank fastest → slowest. Each batch gets a
  // sequence number so a slow older batch can't overwrite a newer one.
  const pingSeq = useRef(0);
  const pingAll = useCallback(async () => {
    if (configs.length === 0) return;
    const seq = ++pingSeq.current;
    setPinging(true);
    const entries = await Promise.all(configs.map(async (c) => {
      if (!c.host) return [c.name, -1] as const;
      const res = await invoke<{ ok: boolean; ms: number }>('vpn_ping', { host: c.host });
      return [c.name, res?.ok ? res.ms : -1] as const;
    }));
    if (seq !== pingSeq.current) return;
    setPings(Object.fromEntries(entries));
    setPinging(false);
  }, [configs]);

  // Re-runs whenever the config list changes (import / forget), with the fresh list.
  useEffect(() => { void pingAll(); }, [pingAll]);
  useEffect(() => () => { pingSeq.current++; }, []); // drop in-flight batches on unmount

  // Live traffic while connected — only for the tunnel we know we started.
  useEffect(() => {
    if (!activeName) { setTraffic(null); return; }
    let alive = true;
    const poll = async () => {
      const res = await invoke<{ ok: boolean; rx: number; tx: number }>('vpn_traffic', { name: activeName });
      if (alive && res?.ok) setTraffic({ rx: res.rx, tx: res.tx });
    };
    void poll();
    const t = window.setInterval(() => void poll(), 2000);
    return () => { alive = false; clearInterval(t); };
  }, [activeName]);

  // Servers sorted by latency (failed/unknown sink to the bottom).
  const ranked = [...configs].sort((a, b) => {
    const pa = pings[a.name]; const pb = pings[b.name];
    const va = pa == null || pa < 0 ? Number.POSITIVE_INFINITY : pa;
    const vb = pb == null || pb < 0 ? Number.POSITIVE_INFINITY : pb;
    return va - vb;
  });

  const markCycled = () => { setCanReconnect(true); try { localStorage.setItem(CYCLED_KEY, '1'); } catch { /* best-effort */ } };

  const doConnect = useCallback(async (server: string): Promise<boolean> => {
    const res = await invoke<{ ok: boolean; error?: string; killswitch_error?: string | null; note?: string | null }>('vpn_connect', { server });
    if (res?.ok) {
      connectedServer = server; setConnected(true); addAudit('VPN', `Connected: ${server}${res.note ? ` (${res.note})` : ''}`, 'ok'); void refreshKs();
      // The tunnel is up but the kill switch couldn't add its permit — the
      // previous filters stay armed, so traffic may be blocked until re-armed.
      if (res.killswitch_error) {
        showNotif(`Kill switch couldn't update for the new tunnel: ${res.killswitch_error}`, '⚠');
        addAudit('KILL SWITCH', `Re-arm failed: ${res.killswitch_error}`, 'warn');
      }
      return true;
    }
    showNotif(res?.error || 'Connect failed (is WireGuard installed?)', '✕');
    addAudit('VPN', `Connect ${server}: ${res?.error ?? 'failed'}`, 'warn');
    return false;
  }, [refreshKs]);

  const doDisconnect = useCallback(async (): Promise<boolean> => {
    const res = await invoke<{ ok: boolean; error?: string }>('vpn_disconnect');
    void refreshKs();
    if (!res?.ok) {
      const msg = res?.error || 'Disconnect failed — the tunnel may still be up';
      showNotif(msg, '✕');
      addAudit('VPN', `Disconnect: ${msg}`, 'warn');
      return false;
    }
    connectedServer = null;
    setConnected(false);
    return true;
  }, [refreshKs]);

  const connect = async () => {
    if (!selected) { showNotif('Import and select a server first', '⚠'); return; }
    setBusy(true);
    const ok = await doConnect(selected);
    setBusy(false);
    if (ok) showNotif(`Connected to ${labelFor(selected)}`, '✓');
  };

  const disconnect = async () => {
    setBusy(true);
    const ok = await doDisconnect();
    setBusy(false);
    if (!ok) return;
    markCycled();              // a connect→disconnect cycle has now happened
    showNotif('Tunnel stopped', '✓');
    addAudit('VPN', 'Disconnected', 'info');
  };

  const reconnect = async () => {
    if (!selected) return;
    setBusy(true);
    if (!(await doDisconnect())) { setBusy(false); return; }
    await new Promise((r) => setTimeout(r, 600));
    const ok = await doConnect(selected);
    setBusy(false);
    showNotif(ok ? `Reconnected to ${labelFor(selected)}` : 'Reconnect failed', ok ? '✓' : '✕');
  };

  // Switch the active location from the picker: select it, and if a tunnel is
  // already up, move it there (disconnect → reconnect to the chosen server).
  const switchTo = async (name: string) => {
    setSelected(name);
    setPickerOpen(false);
    if (!connected) { showNotif(`Location set to ${labelFor(name)}`, '✓'); return; }
    setBusy(true);
    if (!(await doDisconnect())) { setBusy(false); return; }
    await new Promise((r) => setTimeout(r, 600));
    const ok = await doConnect(name);
    setBusy(false);
    markCycled();
    showNotif(ok ? `Switched to ${labelFor(name)}` : 'Switch failed', ok ? '✓' : '✕');
  };

  const importConfig = async (replace = false) => {
    const label = impName.trim();
    if (!label) { showNotif('Give the server a name', '⚠'); return; }
    if (!canonicalTunnelName(label)) { showNotif('Use letters, digits, - or _ in the name', '⚠'); return; }
    if (!impRaw.includes('[Interface]') || !impRaw.includes('[Peer]')) { showNotif('That doesn\'t look like a WireGuard .conf', '⚠'); return; }
    const res = await invoke<{ ok: boolean; name?: string; exists?: boolean; error?: string }>('import_wg_config', { raw: impRaw, name: label, replace });
    if (res && !res.ok && res.exists && res.name) {
      const existing = configs.find((c) => c.name === res.name);
      showConfirm(
        `Replace "${existing ? labelOf(existing) : res.name}"?`,
        `"${label}" is saved as tunnel "${res.name}", and a tunnel with that name already exists${existing ? ` ("${labelOf(existing)}")` : ''}. Replacing overwrites its WireGuard configuration and keys. To keep both, choose a name that differs in letters or digits, not only in spaces or symbols.`,
        () => void importConfig(true),
        undefined,
        { confirmLabel: 'Replace', cancelLabel: 'Keep the existing one' },
      );
      return;
    }
    if (res?.ok && res.name) {
      const name = res.name; // the backend's canonical name is the identity
      const country = impCountry || deriveCountryCode(impLoc);
      const location = impLoc.trim() || (country ? countryName(country) : label);
      const cfg: VpnConfig = { name, label, host: parseEndpoint(impRaw), location, country };
      const next = [...configs.filter((c) => c.name !== name), cfg];
      setConfigs(next); saveConfigs(next); setSelected(name);
      setImpName(''); setImpCountry(''); setImpLoc(''); setImpRaw('');
      showNotif(name === label ? `Imported "${label}"` : `Imported "${label}" as tunnel "${name}"`, '✓');
      addAudit('VPN', `Config imported: ${label}${name !== label ? ` (tunnel ${name})` : ''}${replace ? ', replaced the existing one' : ''}`, 'ok');
      // No explicit pingAll() here: it would close over the OLD config list.
      // The [pingAll] effect re-runs with the new list on the next render.
    } else {
      showNotif(res?.error || 'Import failed', '✕');
    }
  };

  // Forget deletes the imported config (and its keys) from disk too, so a
  // stale or broken config can't keep blocking the kill switch.
  const forget = (name: string) => {
    const label = labelFor(name);
    showConfirm(
      `Forget "${label}"?`,
      'Removes it from the list and deletes its WireGuard configuration and keys from this PC. You can import it again later.',
      async () => {
        const res = await invoke<{ ok: boolean; error?: string; killswitch_error?: string | null }>('vpn_forget', { name });
        if (!res?.ok) { showNotif(res?.error || 'Could not forget this server', '✕'); return; }
        const next = configs.filter((c) => c.name !== name);
        setConfigs(next); saveConfigs(next);
        if (selected === name) setSelected(next[0]?.name ?? '');
        addAudit('VPN', `Forgot ${label}: config deleted`, 'ok');
        if (res.killswitch_error) showNotif(`Kill switch couldn't update: ${res.killswitch_error}`, '⚠');
        else showNotif(`Forgot "${label}"`, '✓');
      },
      undefined,
      { confirmLabel: 'Forget and delete' },
    );
  };

  const toggleKillswitch = async () => {
    const enabling = !armed;
    const act = async () => {
      setKsBusy(true);
      const res = await invoke<KillswitchStatus>('vpn_killswitch', { enable: enabling });
      setKsBusy(false);
      if (res?.ok) {
        setKsError(null);
        if (res.armed && res.warning) {
          showNotif('Kill switch armed — with a caveat, see the kill switch card', '⚠');
          addAudit('KILL SWITCH', res.warning, 'warn');
        } else {
          showNotif(res.armed ? 'Kill switch armed — WFP filters live' : 'Kill switch disarmed', '✓');
        }
      } else {
        const msg = res?.error || 'Kill switch change failed (desktop app / admin required)';
        setKsError({ msg, items: res?.endpoint_errors ?? [], dir: res?.config_dir });
        showNotif(enabling ? 'Kill switch NOT armed — see the kill switch card' : msg, '✕');
        addAudit('KILL SWITCH', msg, 'warn');
      }
      void refreshKs();
    };
    if (enabling && !tunnelUp) {
      showConfirm('Arm kill switch with no tunnel up?', 'No WireGuard tunnel is detected. Arming now blocks ALL non-loopback traffic at the kernel network layer until a tunnel comes up — your internet will appear to stop. Continue?', () => void act());
    } else { void act(); }
  };

  // What the live filters let through to reach the VPN server(s): hostnames
  // with the addresses they resolved to, flagged when last-known addresses
  // stand in for a failed lookup.
  const permitText = (ks?.endpoint_hosts ?? [])
    .map((h) => (h.source === 'literal' ? h.endpoint : `${h.endpoint} → ${h.addrs.join(', ')}${h.source === 'snapshot' ? ' (last-known)' : ''}`))
    .join('; ') || (ks?.endpoints ?? []).join(', ');

  const tunnelText = !ks && !connected ? 'unknown' : connected ? 'up' : 'down';
  const tunnelName = connected ? (activeName ? labelFor(activeName) : 'unidentified tunnel') : (selected ? labelFor(selected) : '—');
  const activePing = pings[activeName ?? selected];

  return (
    <>
      <div className="page-header">
        <div className="page-title">VPN Manager</div>
        <div className="page-sub">WireGuard tunnels with a kernel-enforced kill switch that blocks traffic the instant the VPN drops.</div>
      </div>

      {/* Connection + traffic */}
      <div className="card mb8">
        <div className="card-title"><Network aria-hidden strokeWidth={1.75} />
          Connection
          <span className={`sec-badge ${connected ? 'badge-ok' : 'badge-neutral'} hw-title-end`} role="status">
            {!ks && !connected ? 'status unknown' : connected ? 'tunnel up' : 'disconnected'}
          </span>
        </div>
        <dl className="hw-kv">
          <div><dt>State</dt><dd className={connected ? 'hw-tone-ok' : undefined}>{tunnelText}</dd></div>
          <div><dt>{connected ? 'Tunnel' : 'Selected'}</dt><dd title={tunnelName}>{tunnelName}</dd></div>
          <div><dt>Down</dt><dd>{activeName && traffic ? fmtBytes(traffic.rx) : '—'}</dd></div>
          <div><dt>Up</dt><dd>{activeName && traffic ? fmtBytes(traffic.tx) : '—'}</dd></div>
          <div><dt>Ping</dt><dd className={pingTone(activePing)}>{(activeName ?? selected) ? pingText(activePing) : '—'}</dd></div>
        </dl>
        <div className="btn-row">
          <button type="button" className="btn btn-primary" disabled={busy || connected || !selected} onClick={() => void connect()}><Plug aria-hidden strokeWidth={1.75} /> Connect</button>
          <button type="button" className="btn btn-ghost" disabled={busy || !connected} onClick={() => void disconnect()}><Unplug aria-hidden strokeWidth={1.75} /> Disconnect</button>
          {/* Grayed out until a first connect → disconnect cycle has happened. */}
          <button type="button" className="btn btn-ghost" disabled={busy || !canReconnect || !selected} onClick={() => void reconnect()} title={canReconnect ? 'Disconnect then reconnect the selected server' : 'Connect and disconnect once to enable'}><RefreshCw aria-hidden strokeWidth={1.75} /> Reconnect</button>
          <button type="button" className="btn btn-ghost" disabled={busy || configs.length === 0} onClick={() => setPickerOpen(true)} title="Pick a location from your imported servers"><MapPin aria-hidden strokeWidth={1.75} /> Change location</button>
        </div>
        <div className="hw-note">
          Requires the official WireGuard client (DeBloater → App Installer). GridLock drives its tunnel service.
        </div>
      </div>

      {/* Server locations, ranked by latency */}
      <div className="card mb8">
        <div className="card-title"><MapPin aria-hidden strokeWidth={1.75} />
          Locations <span className="hw-title-sub">fastest first</span>
          <button type="button" className="btn btn-quiet" disabled={pinging || configs.length === 0} onClick={() => void pingAll()}><RefreshCw aria-hidden strokeWidth={1.75} /> {pinging ? 'Pinging…' : 'Refresh pings'}</button>
        </div>
        {configs.length === 0 ? (
          <div className="empty">No servers yet. Import a WireGuard <span className="mono">.conf</span> below.</div>
        ) : ranked.map((c) => {
          const ms = pings[c.name];
          const isSel = selected === c.name;
          const code = cfgCode(c);
          return (
            <div className={`sec-item hw-loc${isSel ? ' is-selected' : ''}`} key={c.name}>
              <button
                type="button"
                className="btn-reset hw-loc-main"
                aria-pressed={isSel}
                aria-label={`Select ${c.location} (${labelOf(c)})`}
                onClick={() => setSelected(c.name)}>
                <span className="hw-radio" aria-hidden />
                <span className="hw-flag" aria-hidden>{code ? <span className="flag">{flagEmoji(code)}</span> : <Globe size={14} strokeWidth={1.75} />}</span>
                <span className="sec-text">
                  <span className="sec-name">
                    {c.location}
                    {activeName === c.name && <span className="sec-badge badge-ok">active</span>}
                  </span>
                  <span className="sec-desc mono hw-ellipsis">{code ? `${countryName(code)} · ` : ''}{c.host || labelOf(c)}</span>
                </span>
              </button>
              <span className={`num hw-ping ${pingTone(ms)}`}>{pingText(ms)}</span>
              <button type="button" className="btn btn-quiet" aria-label={`Forget ${labelOf(c)}`} onClick={() => forget(c.name)}>Forget</button>
            </div>
          );
        })}
      </div>

      {/* WFP kill switch */}
      <div className="card mb8">
        <div className="card-title"><Ban aria-hidden strokeWidth={1.75} />
          WFP kill switch <span className="sec-badge badge-neutral hw-tag">kernel-enforced</span>
          <button type="button" className="btn btn-quiet" onClick={() => void refreshKs()}><RefreshCw aria-hidden strokeWidth={1.75} /> Refresh</button>
        </div>
        <div className="sec-item">
          <span className="sec-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">Block traffic outside the tunnel</div>
            <div className="sec-desc">
              {tunnelUp ? <span className="hw-tone-ok">tunnel detected ({ks?.tunnel_count ?? 1})</span> : <span className="hw-tone-warn">no tunnel up</span>}
              {armed ? (permitText
                ? <> · VPN endpoints permitted: <span className="mono">{permitText}</span></>
                : <> · <span className="hw-tone-warn">no VPN endpoint permitted</span></>) : null}
            </div>
          </div>
          <span className={`sec-badge ${armed ? 'badge-ok' : 'badge-neutral'}`} aria-hidden>{ksBusy ? 'saving' : armed ? 'armed' : 'off'}</span>
          <Switch label={`Kill switch: ${armed ? 'armed' : 'off'}`} checked={armed} disabled={ksBusy} onChange={(next) => { if (next !== armed) void toggleKillswitch(); }} />
        </div>
        {armed && ks?.warning && (
          <div className="alert alert-warn mt8" role="status">
            <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
            <div>{ks.warning}</div>
          </div>
        )}
        {ksError && (
          <div className="alert alert-danger mt8" role="alert">
            <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
            {ksError.items.length ? (
              <div>
                <b>Kill switch not armed.</b> No address could be permitted for these VPN endpoints, so those servers could not connect while armed:
                {ksError.items.map((x) => <div key={x} className="mono">{x}</div>)}
                Check your connection/DNS, or fix or delete that <span className="mono">.conf</span>
                {ksError.dir ? <> in <span className="mono">{ksError.dir}</span></> : null} (Forget only hides a server
                from the list above), then try again.
              </div>
            ) : <div>{ksError.msg}</div>}
          </div>
        )}
        <p className="hw-para">
          Installs Windows Filtering Platform (WFP) filters in a dynamic Base Filtering Engine session, evaluated in the
          kernel network stack. When the tunnel drops, every non-loopback packet not going through the tunnel or to its
          endpoint is blocked. Filters are added from user mode (no kernel driver, anti-cheat-safe) and clear automatically
          if GridLock exits or you reboot.
        </p>
      </div>

      {/* Import */}
      <div className="card mb8">
        <div className="card-title"><Download aria-hidden strokeWidth={1.75} />Import WireGuard config</div>
        <p className="hw-para hw-para-top">
          Paste a <span className="mono">.conf</span> from your provider (Mullvad, ProtonVPN, a self-hosted peer…). It is
          checked for <span className="mono">[Interface]</span>/<span className="mono">[Peer]</span> and stored locally — keys never
          leave your machine. The endpoint is detected so its latency can be measured.
        </p>
        <div className="hw-fields">
          <label className="hw-field">
            <span>Server name</span>
            <input placeholder="e.g. mullvad-ams" value={impName} onChange={(e) => setImpName(e.target.value)} />
          </label>
          <label className="hw-field">
            <span>Country</span>
            <select value={impCountry} onChange={(e) => setImpCountry(e.target.value)} title="Sets the flag shown in the location list">
              <option value="">Choose…</option>
              {COUNTRIES.map((c) => <option key={c.code} value={c.code}>{c.name}</option>)}
            </select>
          </label>
          <label className="hw-field">
            <span>City / label <i>optional</i></span>
            <input placeholder="e.g. Amsterdam" value={impLoc} onChange={(e) => setImpLoc(e.target.value)} />
          </label>
        </div>
        <label className="hw-field hw-field-wide">
          <span>Config (.conf contents)</span>
          <textarea
            className="hw-conf"
            spellCheck={false}
            placeholder={'[Interface]\nPrivateKey = …\nAddress = …\n\n[Peer]\nPublicKey = …\nEndpoint = …:51820\nAllowedIPs = 0.0.0.0/0'}
            value={impRaw}
            onChange={(e) => setImpRaw(e.target.value)}
          />
        </label>
        <div className="btn-row">
          <button type="button" className="btn btn-ghost" onClick={() => void importConfig()}><Download aria-hidden strokeWidth={1.75} /> Import config</button>
        </div>
      </div>

      {/* Change-location picker — two columns of your imported servers, fastest
          first, flag + country + live latency. Click one to switch the tunnel. */}
      {pickerOpen && (
        <Modal title="Change location" onClose={() => setPickerOpen(false)} width="min(760px, 90vw)">
          <div className="alert alert-info">
            <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
            <div>Pick one of your imported servers{connected ? ' — the tunnel will move to it' : ''}. Sorted fastest first.</div>
          </div>
          {ranked.length === 0 ? (
            <div className="empty">No servers imported yet. Import a WireGuard <span className="mono">.conf</span> first.</div>
          ) : (
            <div className="hw-pick-grid">
              {ranked.map((c) => {
                const ms = pings[c.name];
                const code = cfgCode(c);
                const isSel = selected === c.name;
                return (
                  <button
                    type="button"
                    key={c.name}
                    className={`hw-pick${isSel ? ' is-selected' : ''}`}
                    aria-pressed={isSel}
                    onClick={() => void switchTo(c.name)}
                    disabled={busy}
                    title={`Switch to ${labelOf(c)}`}
                  >
                    <span className="hw-flag" aria-hidden>{code ? <span className="flag">{flagEmoji(code)}</span> : <Globe size={14} strokeWidth={1.75} />}</span>
                    <span className="hw-pick-text">
                      <span className="hw-pick-name">
                        {code ? countryName(code) : c.location}
                        {activeName === c.name && <span className="sec-badge badge-ok">active</span>}
                      </span>
                      <span className="hw-pick-sub">{labelOf(c)}</span>
                    </span>
                    <span className={`num hw-ping ${pingTone(ms)}`}>{pingText(ms)}</span>
                  </button>
                );
              })}
            </div>
          )}
          <div className="flex-between mt12">
            <button type="button" className="btn btn-quiet" disabled={pinging || configs.length === 0} onClick={() => void pingAll()}><RefreshCw aria-hidden strokeWidth={1.75} /> {pinging ? 'Pinging…' : 'Refresh pings'}</button>
            <button type="button" className="btn btn-ghost" onClick={() => setPickerOpen(false)}>Close</button>
          </div>
        </Modal>
      )}
    </>
  );
}
