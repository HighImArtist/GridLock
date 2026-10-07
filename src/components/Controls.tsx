// Small shared controls of the design system (see DESIGN.md): a real switch,
// segmented tabs and a stat cell. Styling lives in styles/system.css.
import type { ComponentType, ReactNode } from 'react';
import type { LucideProps } from 'lucide-react';

/** Accessible on/off switch (native checkbox with role=switch). */
export function Switch({ checked, onChange, label, disabled, id }: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
  id?: string;
}) {
  return (
    <span className="switch">
      <input
        id={id}
        type="checkbox"
        role="switch"
        aria-label={label}
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span className="track" aria-hidden />
    </span>
  );
}

export interface SegOption<T extends string> { id: T; label: ReactNode; title?: string; icon?: ComponentType<LucideProps> }

/** Segmented tabs. Arrow keys move between options (roving focus). */
export function Seg<T extends string>({ options, value, onChange, label }: {
  options: SegOption<T>[];
  value: T;
  onChange: (id: T) => void;
  label: string;
}) {
  const move = (dir: number) => {
    const i = options.findIndex((o) => o.id === value);
    const next = options[(i + dir + options.length) % options.length];
    onChange(next.id);
    requestAnimationFrame(() => document.getElementById(`seg-${next.id}`)?.focus());
  };
  return (
    <div className="seg" role="tablist" aria-label={label}
      onKeyDown={(e) => {
        if (e.key === 'ArrowRight') { e.preventDefault(); move(1); }
        else if (e.key === 'ArrowLeft') { e.preventDefault(); move(-1); }
      }}>
      {options.map((o) => (
        <button
          type="button"
          role="tab"
          id={`seg-${o.id}`}
          key={o.id}
          title={o.title}
          aria-selected={o.id === value}
          tabIndex={o.id === value ? 0 : -1}
          onClick={() => onChange(o.id)}
        >
          {o.icon && <o.icon aria-hidden strokeWidth={1.75} />}
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** One cell of a .stat-strip: label, big mono value, optional sub + children. */
export function Stat({ label, value, unit, sub, aside, children }: {
  label: ReactNode;
  value: ReactNode;
  unit?: string;
  sub?: ReactNode;
  aside?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="stat">
      <div className="stat-k"><span>{label}</span>{aside}</div>
      <div className="stat-v">{value}{unit && <small>{unit}</small>}</div>
      {sub && <div className="stat-sub">{sub}</div>}
      {children}
    </div>
  );
}
