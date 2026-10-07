// Protection boosters: stronger Microsoft Defender settings, each one a switch
// whose state is read back from Defender itself (never assumed). Grouped like
// the backend catalog; the strict group warns about what it can break.
import { useMemo, useState } from 'react';
import { ExternalLink, RefreshCw, ShieldPlus, Sparkles } from 'lucide-react';
import { Switch } from './Controls';
import { invoke } from '../ipc';
import { useSwr } from '../hooks/useSwr';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';
import { addAudit } from '../ui/audit';
import type { Booster, BoosterState } from '../types';

type SetResult = { ok: boolean; error?: string; needs_admin?: boolean; applied?: string[]; refused?: string[] };

export function DefenderBoosters() {
  const { data, refresh, loading } = useSwr<BoosterState>('defender_boosters');
  const [busy, setBusy] = useState<string | null>(null);
  const groups = useMemo(() => {
    const m = new Map<string, Booster[]>();
    for (const b of data?.boosters ?? []) m.set(b.group, [...(m.get(b.group) ?? []), b]);
    return [...m.entries()];
  }, [data]);
  const passive = data?.mode && !/normal/i.test(data.mode);
  const recOff = (data?.boosters ?? []).filter((b) => b.recommended && !b.on).length;

  const report = (r: SetResult | null | undefined, what: string) => {
    if (r?.ok) { showNotif(`${what}: on`, '✓'); addAudit('DEFENDER', `${what} enabled`, 'ok'); }
    else if (r?.needs_admin) showNotif(r.error ?? 'Needs administrator', '⚠');
    else { showNotif(r?.error ?? 'Windows refused the change', '✕'); addAudit('DEFENDER', `${what}: ${r?.error ?? 'refused'}`, 'warn'); }
    refresh();
  };

  const toggle = async (b: Booster, on: boolean) => {
    const run = async () => {
      setBusy(b.id);
      const r = await invoke<SetResult>('defender_booster_set', { id: b.id, on });
      setBusy(null);
      if (on) report(r, b.name);
      else {
        if (r?.ok) addAudit('DEFENDER', `${b.name} disabled`, 'warn');
        else showNotif(r?.error ?? 'Windows refused the change', '✕');
        refresh();
      }
    };
    if (on && !b.recommended) showConfirm(`Turn on "${b.name}"?`, `${b.desc}\n\nHeads-up: ${b.caveat}`, () => void run(), undefined, { confirmLabel: 'Turn on' });
    else void run();
  };

  const applyRecommended = async () => {
    setBusy('*');
    const r = await invoke<SetResult>('defender_boosters_recommended');
    setBusy(null);
    report(r, `${r?.applied?.length ?? 0} recommended protections`);
  };

  return (
    <div className="card mb8">
      <div className="card-title"><ShieldPlus aria-hidden strokeWidth={1.75} />
        Protection boosters
        <div className="card-actions">
          <button type="button" className="btn btn-quiet" disabled={loading} onClick={() => refresh()} aria-label="Re-read Defender settings">
            <RefreshCw size={14} strokeWidth={1.75} aria-hidden />
          </button>
          <button type="button" className="btn btn-primary" disabled={!data?.ok || !!busy || recOff === 0} onClick={() => void applyRecommended()}>
            <Sparkles size={14} strokeWidth={1.75} aria-hidden /> {recOff === 0 && data?.ok ? 'Recommended set is on' : busy === '*' ? 'Applying…' : `Turn on recommended (${recOff})`}
          </button>
        </div>
      </div>
      <p className="ex-copy">
        Protections already built into Microsoft Defender that Windows leaves off. Each switch shows what Defender actually has
        in effect; turning one off returns it to the Windows default.
      </p>
      {!data ? (
        <div className="ex-status">Reading Defender settings…</div>
      ) : !data.ok ? (
        <div className="ex-status ovt-warn">{data.error}</div>
      ) : (
        <>
          <div className="sc-boost-state">
            <span>Smart App Control <b>{data.smart_app_control}</b></span>
            <span>SmartScreen <b>{data.smartscreen}</b></span>
            <span>Tamper protection <b>{data.tamper ? 'on' : 'off'}</b></span>
            <span>Signatures <b>{data.signature_age_days != null ? `${data.signature_age_days} day(s) old` : 'unknown'}</b></span>
            <button type="button" className="btn btn-quiet" onClick={() => void invoke('open_windows_page', { page: 'reputation' })}>
              <ExternalLink size={14} strokeWidth={1.75} aria-hidden /> Reputation settings
            </button>
          </div>
          {passive && <div className="alert alert-warn">Defender is in <b>{data.mode}</b> mode — another antivirus is in charge, so these settings may have no effect.</div>}
          {!data.elevated && <div className="ex-status ovt-warn">Read-only: restart GridLock as administrator to change these.</div>}
          {groups.map(([group, items]) => (
            <div key={group} className="sc-boost-group">
              <div className="sc-boost-label">{group}</div>
              {items.map((b) => (
                <div className="sec-item" key={b.id}>
                  <div className="sec-text">
                    <div className="sec-name">{b.name}{b.recommended ? null : <span className="sec-badge badge-warn">strict</span>}</div>
                    <div className="sec-desc">{b.desc}{b.caveat ? ` ${b.caveat}` : ''}</div>
                  </div>
                  <Switch checked={b.on} disabled={!data.elevated || !!busy || (b.on && !b.reversible)} label={b.name} onChange={(on) => void toggle(b, on)} />
                </div>
              ))}
            </div>
          ))}
        </>
      )}
    </div>
  );
}
