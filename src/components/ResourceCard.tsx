// GridLock v3 ResourceCard — a reusable, lightweight resource tile.
//
//   Collapsed: title + icon + SVG circular progress showing the live percentage.
//   Expanded : click to smoothly reveal a detail grid (per-core usage, clocks,
//              process lists, etc.).
//
// Pure SVG + CSS transitions — no charting/animation libraries, so it stays
// cheap enough to render many cards at the metrics cadence. All colour comes
// from CSS custom properties (electric-blue accent), so it re-themes for free.
import { useId, useState, type ReactNode } from 'react';
import { Modal } from './Modal';

export interface CardDetail {
  label: string;
  value: ReactNode;
}

export interface ResourceCardProps {
  title: string;
  icon: ReactNode;
  /** Big readout under the ring, e.g. "42%", "58°C", "12.4 GB". */
  value: ReactNode;
  /** 0–100 ring fill. Omit for a metric with no natural percentage. */
  percent?: number;
  /** Ring/accent colour. Defaults to the electric-blue accent. */
  color?: string;
  /** Drill-down rows revealed on click. Omit to make the card non-expandable. */
  details?: CardDetail[];
  /** Optional free-form node rendered below the detail grid (e.g. a process list). */
  children?: ReactNode;
  /** Controlled-expansion override; defaults to internal state. */
  defaultExpanded?: boolean;
}

function Ring({ percent, color }: { percent: number; color: string }) {
  const size = 96;
  const stroke = 8;
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  const clamped = Math.max(0, Math.min(100, percent));
  const offset = c * (1 - clamped / 100);
  const gradId = useId();
  return (
    <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} className="rc-ring">
      <defs>
        <linearGradient id={gradId} x1="0%" y1="0%" x2="100%" y2="100%">
          <stop offset="0%" stopColor={color} stopOpacity="0.6" />
          <stop offset="100%" stopColor={color} />
        </linearGradient>
      </defs>
      <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="var(--border)" strokeWidth={stroke} />
      <circle
        cx={size / 2}
        cy={size / 2}
        r={r}
        fill="none"
        stroke={`url(#${gradId})`}
        strokeWidth={stroke}
        strokeLinecap="round"
        strokeDasharray={c}
        strokeDashoffset={offset}
        transform={`rotate(-90 ${size / 2} ${size / 2})`}
        style={{ transition: 'stroke-dashoffset 0.5s ease' }}
      />
    </svg>
  );
}

export function ResourceCard({
  title,
  icon,
  value,
  percent,
  color = 'var(--accent)',
  details,
  children,
  defaultExpanded = false,
}: ResourceCardProps) {
  const [expanded, setExpanded] = useState(defaultExpanded);
  const expandable = Boolean(details?.length || children);

  return (
    <div
      className={`rc-card${expanded ? ' rc-expanded' : ''}${expandable ? ' rc-clickable' : ''}`}
      onClick={expandable ? () => setExpanded((e) => !e) : undefined}
      role={expandable ? 'button' : undefined}
      aria-expanded={expandable ? expanded : undefined}
      tabIndex={expandable ? 0 : undefined}
      onKeyDown={
        expandable
          ? (e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                setExpanded((v) => !v);
              }
            }
          : undefined
      }
    >
      <div className="rc-head">
        <span className="rc-icon" style={{ color }}>
          {icon}
        </span>
        <span className="rc-title">{title}</span>
        {expandable && <span className={`rc-chevron${expanded ? ' rc-chevron-open' : ''}`}>⌄</span>}
      </div>

      <div className="rc-body">
        {typeof percent === 'number' ? (
          <div className="rc-gauge">
            <Ring percent={percent} color={color} />
            <div className="rc-gauge-value">{value}</div>
          </div>
        ) : (
          <div className="rc-flat-value" style={{ color }}>
            {value}
          </div>
        )}
      </div>

      {expandable && expanded && (
        <Modal
          title={<span><span style={{ color, marginRight: 8 }}>{icon}</span>{title}</span>}
          onClose={() => setExpanded(false)}
        >
          {details && details.length > 0 && (
            <div className="rc-detail-grid">
              {details.map((d, i) => (
                <div className="rc-detail" key={i}>
                  <div className="rc-detail-label">{d.label}</div>
                  <div className="rc-detail-value">{d.value}</div>
                </div>
              ))}
            </div>
          )}
          {children}
        </Modal>
      )}
    </div>
  );
}
