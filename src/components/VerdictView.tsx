// One file verdict, shown the same way in the manual scan result and the
// interceptor's alert: level badge + headline, the reasons (worst first, each
// with a tone icon), then the raw facts for people who want them.
import { CircleAlert, CircleCheck, Info, TriangleAlert } from 'lucide-react';
import type { EngineResult, FileVerdict, VerdictReason } from '../types';

export const LEVEL_BADGE: Record<FileVerdict['level'], string> = {
  clean: 'badge-ok',
  caution: 'badge-warn',
  suspicious: 'badge-danger',
  malicious: 'badge-danger',
};

function ReasonIcon({ tone }: { tone: VerdictReason['tone'] }) {
  const p = { size: 14, strokeWidth: 1.75, 'aria-hidden': true } as const;
  if (tone === 'bad') return <CircleAlert {...p} color="var(--red)" />;
  if (tone === 'warn') return <TriangleAlert {...p} color="var(--orange)" />;
  if (tone === 'good') return <CircleCheck {...p} color="var(--green)" />;
  return <Info {...p} color="var(--text3)" />;
}

const engineText = (e: EngineResult, what: string) =>
  e.state === 'clean' ? 'no threats'
    : e.state === 'detected' ? `DETECTED — ${e.threats.join(', ')}`
    : e.state === 'unavailable' ? `unavailable (${e.error})`
    : `not applicable to this ${what}`;

const ZONES = ['this computer', 'local network', 'trusted site', 'internet', 'restricted site'];

export function VerdictView({ v, compact = false }: { v: FileVerdict; compact?: boolean }) {
  const vt = v.vt_status === 'found' ? `${v.vt_malicious}/${v.vt_total} engines flagged`
    : v.vt_status === 'unknown' ? 'never seen'
    : v.vt_status === 'rate_limited' ? 'skipped (4/min limit)' : 'off (add a key in Security Center)';
  const origin = v.motw
    ? `${ZONES[v.motw.zone] ?? 'unknown'}${v.motw.host_url ? ` · ${v.motw.host_url}` : v.motw.referrer_url ? ` · ${v.motw.referrer_url}` : ''}`
    : v.internet ? 'new download (no web mark yet)' : 'no download mark';
  return (
    <div className="vd">
      <div className="vd-head">
        <span className={`sec-badge ${LEVEL_BADGE[v.level]}`}>{v.level}</span>
        <span className="vd-headline">{v.headline}</span>
      </div>
      <ul className="vd-reasons">
        {v.reasons.map((r, i) => (
          <li key={i} className={`vd-r vd-${r.tone}`}><ReasonIcon tone={r.tone} /><span>{r.text}</span></li>
        ))}
      </ul>
      {!compact && (
        <dl className="ex-facts">
          <dt>File</dt><dd className="ex-wrap">{v.path}</dd>
          <dt>Size</dt><dd className="num">{(v.size / 1048576).toFixed(2)} MB</dd>
          <dt>Defender</dt><dd>{engineText(v.defender, 'file')}</dd>
          {v.amsi.state !== 'skipped' && (<><dt>Script scan</dt><dd>{engineText(v.amsi, 'file')}</dd></>)}
          <dt>Signature</dt><dd>{v.signed ? `valid · ${v.signer || 'publisher'}` : v.signature}</dd>
          <dt>Origin</dt><dd className="ex-wrap">{origin}</dd>
          <dt>VirusTotal</dt><dd>{vt}</dd>
          {v.pe && (<><dt>Program</dt><dd>{[v.pe.dll ? 'DLL' : 'EXE', v.pe.dotnet ? '.NET' : null, v.pe.packer ? `packed: ${v.pe.packer}` : null].filter(Boolean).join(' · ')}</dd></>)}
          {v.archive && (<><dt>Archive</dt><dd>{v.archive.entries} files · {v.archive.runnable} can run code{v.archive.encrypted ? ` · ${v.archive.encrypted} password-protected` : ''}</dd></>)}
          <dt>Entropy</dt><dd className="num">{v.entropy}</dd>
          <dt>SHA256</dt><dd className="num ex-wrap">{v.sha256}</dd>
        </dl>
      )}
    </div>
  );
}
