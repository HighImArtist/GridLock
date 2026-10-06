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

interface VpnConfig { name: string; host: string; location: string; country?: string }

// The country code for a config — explicit `country` if set, else best-effort
// derived from the free-text label (so pre-picker configs still show a flag).
const cfgCode = (c: VpnConfig): string => c.country || deriveCountryCode(c.location);

const CONFIGS_KEY = 'gl-vpn-configs-v2';
const CYCLED_KEY = 'gl-vpn-cycled';

// Which config GridLock itself last connected this session. `killswitch_status`
// only reports THAT a tunnel is up, not which one, so the UI names the server
// only when it knows (a tunnel brought up elsewhere shows as a generic one).
let connectedServer: string | null = null;

function loadConfigs(): VpnConfig[] {
  try {
    const raw = JSON.parse(localStorage.getItem(CONFIGS_KEY) || '[]');
    if (Array.isArray(raw)) return raw.filter((c) => c && typeof c.name === 'string');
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

// Ping → colour + label rating.
function pingColor(ms: number | undefined): string {
  if (ms == null) return 'var(--text3)';
  if (ms < 0) return 'var(--red)';
  if (ms < 60) return 'var(--green)';
  if (ms < 140) return 'var(--orange)';
  return 'var(--red)';
}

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
  const armed = ks?.armed ?? false;
  const tunnelUp = ks?.tunnel_found ?? false;
  const tunnelKnown = ks !== undefined;
  useEffect(() => {
    setConnected(tunnelUp);
    if (tunnelKnown && !tunnelUp) connectedServer = null; // only forget on a real "no tunnel" read
  }, [tunnelUp, tunnelKnown]);
  // The server we know is carrying the tunnel (null when up but unidentified).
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
    const res = await invoke<{ ok: boolean; error?: string; killswitch_error?: string | null }>('vpn_connect', { server });
    if (res?.ok) {
      connectedServer = server; setConnected(true); addAudit('VPN', `Connected: ${server}`, 'ok'); void refreshKs();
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
    if (ok) showNotif(`Connected to ${selected}`, '🌐');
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
    showNotif(ok ? `Reconnected to ${selected}` : 'Reconnect failed', ok ? '🔄' : '✕');
  };

  // Switch the active location from the picker: select it, and if a tunnel is
  // already up, move it there (disconnect → reconnect to the chosen server).
  const switchTo = async (name: string) => {
    setSelected(name);
    setPickerOpen(false);
    if (!connected) { showNotif(`Location set to ${name}`, '📍'); return; }
    setBusy(true);
    if (!(await doDisconnect())) { setBusy(false); return; }
    await new Promise((r) => setTimeout(r, 600));
    const ok = await doConnect(name);
    setBusy(false);
    markCycled();
    showNotif(ok ? `Switched to ${name}` : 'Switch failed', ok ? '🌐' : '✕');
  };

  const importConfig = async () => {
    const name = impName.trim();
    if (!name) { showNotif('Give the server a name', '⚠'); return; }
    if (!impRaw.includes('[Interface]') || !impRaw.includes('[Peer]')) { showNotif('That doesn\'t look like a WireGuard .conf', '⚠'); return; }
    const res = await invoke<{ ok: boolean; error?: string }>('import_wg_config', { raw: impRaw, name });
    if (res?.ok) {
      const country = impCountry || deriveCountryCode(impLoc);
      const location = impLoc.trim() || (country ? countryName(country) : name);
      const cfg: VpnConfig = { name, host: parseEndpoint(impRaw), location, country };
      const next = [...configs.filter((c) => c.name !== name), cfg];
      setConfigs(next); saveConfigs(next); setSelected(name);
      setImpName(''); setImpCountry(''); setImpLoc(''); setImpRaw('');
      showNotif(`Imported "${name}"`, '✓'); addAudit('VPN', `Config imported: ${name}`, 'ok');
      // No explicit pingAll() here: it would close over the OLD config list.
      // The [pingAll] effect re-runs with the new list on the next render.
    } else {
      showNotif(res?.error || 'Import failed', '✕');
    }
  };

  const forget = (name: string) => {
    const next = configs.filter((c) => c.name !== name);
    setConfigs(next); saveConfigs(next);
    if (selected === name) setSelected(next[0]?.name ?? '');
  };

  const toggleKillswitch = async () => {
    const enabling = !armed;
    const act = async () => {
      setKsBusy(true);
      const res = await invoke<KillswitchStatus>('vpn_killswitch', { enable: enabling });
      setKsBusy(false);
      if (res?.ok) showNotif(res.armed ? 'Kill switch ARMED — WFP filters live' : 'Kill switch disarmed', res.armed ? '🛡' : '✓');
      else { const msg = res?.error || 'Kill switch change failed (desktop app / admin required)'; showNotif(msg, '✕'); addAudit('KILL SWITCH', msg, 'warn'); }
      void refreshKs();
    };
    if (enabling && !tunnelUp) {
      showConfirm('Arm kill switch with no tunnel up?', 'No WireGuard tunnel is detected. Arming now blocks ALL non-loopback traffic at the kernel network layer until a tunnel comes up — your internet will appear to stop. Continue?', () => void act());
    } else { void act(); }
  };

  const inputStyle = { width: '100%', boxSizing: 'border-box' as const, background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '8px 12px', color: 'var(--text)', fontSize: 12, outline: 'none' };

  return (
    <>
      <div className="page-header">
        <div className="page-title">VPN Manager</div>
        <div className="page-sub">Connect through a VPN and switch countries. The kill switch cuts your internet the instant the VPN drops, so nothing ever leaks out unprotected.</div>
      </div>

      {/* Connection + traffic */}
      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10 }}>
          <div className="card-title" style={{ margin: 0 }}>Connection</div>
          <span className={`sec-badge ${connected ? 'badge-ok' : 'badge-neutral'}`} role="status">{!ks && !connected ? 'STATUS UNKNOWN' : connected ? (activeName && activeName === selected ? `TUNNEL UP · ${selected}` : activeName ? `TUNNEL UP · ${activeName}` : 'TUNNEL UP') : 'DISCONNECTED'}</span>
        </div>
        <div className="btn-row" style={{ marginBottom: 10 }}>
          <button className="btn btn-success" disabled={busy || connected || !selected} onClick={() => void connect()}>🌐 Connect</button>
          <button className="btn btn-ghost" disabled={busy || !connected} onClick={() => void disconnect()}>⏹ Disconnect</button>
          {/* Grayed out until a first connect → disconnect cycle has happened. */}
          <button className="btn btn-ghost" disabled={busy || !canReconnect || !selected} onClick={() => void reconnect()} title={canReconnect ? 'Disconnect then reconnect the selected server' : 'Connect and disconnect once to enable'}>🔄 Reconnect</button>
          <button className="btn btn-ghost" disabled={busy || configs.length === 0} onClick={() => setPickerOpen(true)} title="Pick a location from your imported servers">📍 Change location</button>
        </div>
        {activeName && (
          <div style={{ display: 'flex', gap: 18, fontSize: 12, color: 'var(--text2)' }}>
            <span>▼ Down: <b style={{ color: 'var(--green)', fontFamily: 'var(--mono)' }}>{traffic ? fmtBytes(traffic.rx) : '—'}</b></span>
            <span>▲ Up: <b style={{ color: 'var(--accent)', fontFamily: 'var(--mono)' }}>{traffic ? fmtBytes(traffic.tx) : '—'}</b></span>
          </div>
        )}
        <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 10, lineHeight: 1.6 }}>
          Requires the official <b>WireGuard</b> client (install it from DeBloater → App Installer). GridLock drives its tunnel service.
        </div>
      </div>

      {/* Server locations, ranked by latency */}
      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
          <div className="card-title" style={{ margin: 0 }}>Locations <span style={{ color: 'var(--text3)', fontWeight: 400 }}>· fastest first</span></div>
          <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={pinging || configs.length === 0} onClick={() => void pingAll()}>{pinging ? 'Pinging…' : '↻ Refresh pings'}</button>
        </div>
        {configs.length === 0 ? (
          <div style={{ fontSize: 12, color: 'var(--text3)' }}>No servers yet — import a WireGuard <span style={{ fontFamily: 'var(--mono)' }}>.conf</span> below.</div>
        ) : ranked.map((c) => {
          const ms = pings[c.name];
          const isSel = selected === c.name;
          return (
            <div
              className="sec-item"
              key={c.name}
              role="button"
              tabIndex={0}
              aria-pressed={isSel}
              aria-label={`Select ${c.location} (${c.name})`}
              onClick={() => setSelected(c.name)}
              onKeyDown={(e) => {
                if (e.target !== e.currentTarget) return; // let the Forget button handle its own keys
                if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setSelected(c.name); }
              }}
              style={{ cursor: 'pointer', borderRadius: 8, background: isSel ? 'var(--surface2)' : undefined, paddingLeft: 8, paddingRight: 8 }}>
              <div className="sec-text">
                <div className="sec-name">
                  {isSel ? '🔘 ' : '⚪ '}
                  {cfgCode(c) && <span className="flag" style={{ marginRight: 6 }}>{flagEmoji(cfgCode(c))}</span>}
                  {c.location}
                  {activeName === c.name && <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>ACTIVE</span>}
                </div>
                <div className="sec-desc" style={{ fontFamily: 'var(--mono)', fontSize: 10 }}>{cfgCode(c) ? `${countryName(cfgCode(c))} · ` : ''}{c.host || c.name}</div>
              </div>
              <span style={{ fontFamily: 'var(--mono)', fontSize: 12, color: pingColor(ms), minWidth: 64, textAlign: 'right' }}>
                {ms == null ? '…' : ms < 0 ? 'timeout' : `${ms} ms`}
              </span>
              <button className="btn btn-ghost" style={{ fontSize: 11, marginLeft: 8 }} aria-label={`Forget ${c.name}`} onClick={(e) => { e.stopPropagation(); forget(c.name); }}>Forget</button>
            </div>
          );
        })}
      </div>

      {/* WFP kill switch */}
      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10 }}>
          <div className="card-title" style={{ margin: 0 }}>WFP Kill Switch <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>KERNEL-ENFORCED</span></div>
          <span className={`sec-badge ${armed ? 'badge-ok' : 'badge-neutral'}`}>{armed ? 'ARMED' : 'OFF'}</span>
        </div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          The kill switch installs <b>Windows Filtering Platform (WFP)</b> filters into a dynamic <b>Base Filtering Engine (BFE)</b>
          session — evaluated <b>in the kernel network stack</b>. The instant the tunnel drops, the kernel itself blocks every
          non-loopback packet that isn't going through the tunnel or to its endpoint, so nothing can leak. GridLock installs the filters
          <b> from user mode</b> (no kernel driver → anti-cheat-safe), and the dynamic session auto-clears if GridLock exits or you reboot.
        </div>
        <div style={{ fontSize: 11, color: 'var(--text3)', margin: '10px 0', lineHeight: 1.7 }}>
          Status: {tunnelUp ? <span style={{ color: 'var(--green)' }}>tunnel detected ({ks?.tunnel_count ?? 1})</span> : <span style={{ color: 'var(--orange)' }}>no tunnel up</span>}
          {ks?.endpoints?.length ? <> · permitted endpoints: <span style={{ fontFamily: 'var(--mono)' }}>{ks.endpoints.join(', ')}</span></> : null}
        </div>
        <div className="btn-row">
          <button className={`btn ${armed ? 'btn-danger' : 'btn-primary'}`} disabled={ksBusy} onClick={() => void toggleKillswitch()}>{ksBusy ? '…' : armed ? '⏸ Disarm Kill Switch' : '🛡 Arm Kill Switch'}</button>
          <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void refreshKs()}>↻ Refresh</button>
        </div>
      </div>

      {/* Import */}
      <div className="card mb8">
        <div className="card-title">Import WireGuard Config</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
          Paste the contents of a <span style={{ fontFamily: 'var(--mono)' }}>.conf</span> from your provider (Mullvad, ProtonVPN, a
          self-hosted peer…). Validated for <span style={{ fontFamily: 'var(--mono)' }}>[Interface]</span>/<span style={{ fontFamily: 'var(--mono)' }}>[Peer]</span>
          and stored locally — keys never leave your machine. The endpoint is auto-detected so its latency can be measured.
        </div>
        <div style={{ display: 'flex', gap: 8, marginBottom: 8 }}>
          <input style={inputStyle} aria-label="Server name" placeholder="Server name (e.g. mullvad-ams)" value={impName} onChange={(e) => setImpName(e.target.value)} />
          <select style={{ ...inputStyle, cursor: 'pointer' }} value={impCountry} onChange={(e) => setImpCountry(e.target.value)} aria-label="Country" title="Country (sets the flag shown in the location list)">
            <option value="">Country…</option>
            {COUNTRIES.map((c) => <option key={c.code} value={c.code}>{c.name}</option>)}
          </select>
          <input style={inputStyle} aria-label="City or label (optional)" placeholder="City / label (optional)" value={impLoc} onChange={(e) => setImpLoc(e.target.value)} />
        </div>
        <textarea
          style={{ ...inputStyle, fontFamily: 'var(--mono)', minHeight: 120, resize: 'vertical' }}
          aria-label="WireGuard config (.conf contents)"
          spellCheck={false}
          placeholder={'[Interface]\nPrivateKey = …\nAddress = …\n\n[Peer]\nPublicKey = …\nEndpoint = …:51820\nAllowedIPs = 0.0.0.0/0'}
          value={impRaw}
          onChange={(e) => setImpRaw(e.target.value)}
        />
        <div className="btn-row" style={{ marginTop: 10 }}>
          <button className="btn btn-primary" onClick={() => void importConfig()}>⬇ Import Config</button>
        </div>
      </div>

      {/* Change-location picker — two columns of your imported servers, fastest
          first, flag + country + live latency. Click one to switch the tunnel. */}
      {pickerOpen && (
        <Modal title="Change location" onClose={() => setPickerOpen(false)} width="min(760px, 90vw)">
          <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 12, lineHeight: 1.5 }}>
            Pick a location from your imported servers{connected ? ' — the tunnel will move to it' : ''}. Sorted fastest first.
          </div>
          {ranked.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--text3)' }}>No servers imported yet — import a WireGuard <span style={{ fontFamily: 'var(--mono)' }}>.conf</span> first.</div>
          ) : (
            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 12, maxHeight: '52vh', overflow: 'auto' }}>
              {[0, 1].map((col) => (
                <div key={col} style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  {ranked.filter((_, i) => i % 2 === col).map((c) => {
                    const ms = pings[c.name];
                    const code = cfgCode(c);
                    const isSel = selected === c.name;
                    return (
                      <button
                        key={c.name}
                        onClick={() => void switchTo(c.name)}
                        disabled={busy}
                        title={`Switch to ${c.name}`}
                        style={{
                          display: 'flex', alignItems: 'center', gap: 10, width: '100%', textAlign: 'left',
                          background: isSel ? 'var(--surface2)' : 'var(--surface)',
                          border: `0.5px solid ${isSel ? 'var(--accent)' : 'var(--border)'}`,
                          borderRadius: 'var(--radius-sm)', padding: '10px 12px',
                          cursor: busy ? 'default' : 'pointer', color: 'var(--text)', opacity: busy ? 0.6 : 1,
                        }}
                      >
                        <span className="flag" style={{ fontSize: 20 }}>{code ? flagEmoji(code) : '🌐'}</span>
                        <span style={{ flex: 1, minWidth: 0 }}>
                          <span style={{ display: 'block', fontSize: 13, fontWeight: 500, whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }}>
                            {code ? countryName(code) : c.location}
                            {activeName === c.name && <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>ACTIVE</span>}
                          </span>
                          <span style={{ display: 'block', fontSize: 10, color: 'var(--text3)', fontFamily: 'var(--mono)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }}>{c.name}</span>
                        </span>
                        <span style={{ fontFamily: 'var(--mono)', fontSize: 12, color: pingColor(ms), minWidth: 56, textAlign: 'right' }}>
                          {ms == null ? '…' : ms < 0 ? 'timeout' : `${ms} ms`}
                        </span>
                      </button>
                    );
                  })}
                </div>
              ))}
            </div>
          )}
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginTop: 14 }}>
            <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={pinging || configs.length === 0} onClick={() => void pingAll()}>{pinging ? 'Pinging…' : '↻ Refresh pings'}</button>
            <button className="btn btn-ghost" onClick={() => setPickerOpen(false)}>Close</button>
          </div>
        </Modal>
      )}
    </>
  );
}
