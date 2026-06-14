// Reusable glassmorphism modal. Backdrop blur + semi-transparent panel; closes
// on an outside click (mousedown on the backdrop) or Escape. All text inside is
// scaled +1.5% relative to the base font for readability (per the v3 spec).
import { useEffect, type ReactNode } from 'react';

export function Modal({ title, onClose, children, width }: { title?: ReactNode; onClose: () => void; children: ReactNode; width?: number | string }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') onClose(); };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [onClose]);

  return (
    // Backdrop: a click that starts AND lands here (outside the panel) closes.
    <div className="glass-backdrop" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="glass-modal" role="dialog" aria-modal="true" style={width ? { width } : undefined}>
        <div className="glass-modal-head">
          {title && <div className="glass-modal-title">{title}</div>}
          <button className="glass-modal-close" aria-label="Close" onClick={onClose}>✕</button>
        </div>
        <div className="glass-modal-body">{children}</div>
      </div>
    </div>
  );
}
