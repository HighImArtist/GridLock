// Reusable glassmorphism modal. Backdrop blur + semi-transparent panel; closes
// on an outside click (mousedown on the backdrop) or Escape. All text inside is
// scaled +1.5% relative to the base font for readability (per the v3 spec).
//
// Rendered through a portal so it always stacks above the app, but React events
// still bubble through portals to the component that rendered it — so the root
// stops click/key propagation. Without that, a modal opened from a clickable
// card (ResourceCard) re-toggled the card on every click inside it, and ✕ could
// never close it. Focus moves into the dialog on open, Tab is kept inside, and
// focus returns to the opener on close.
import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

const FOCUSABLE = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function Modal({ title, onClose, children, width, initialFocus }: {
  title?: ReactNode;
  onClose: () => void;
  children: ReactNode;
  width?: number | string;
  /** CSS selector (within the dialog) to focus first; defaults to the first control. */
  initialFocus?: string;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const titleId = useId();

  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null;
    const root = panel.current;
    const first = (initialFocus && root?.querySelector<HTMLElement>(initialFocus))
      || root?.querySelector<HTMLElement>(FOCUSABLE);
    first?.focus();
    return () => { opener?.focus?.(); };
    // Mount-only: focus once on open, restore once on close.
  }, []);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
      return;
    }
    if (e.key !== 'Tab' || !panel.current) return;
    const items = Array.from(panel.current.querySelectorAll<HTMLElement>(FOCUSABLE));
    if (items.length === 0) return;
    const firstEl = items[0];
    const lastEl = items[items.length - 1];
    if (e.shiftKey && document.activeElement === firstEl) {
      e.preventDefault();
      lastEl.focus();
    } else if (!e.shiftKey && document.activeElement === lastEl) {
      e.preventDefault();
      firstEl.focus();
    }
  };

  return createPortal(
    // Backdrop: a click that starts AND lands here (outside the panel) closes.
    <div
      className="glass-backdrop"
      onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}
      onClick={(e) => e.stopPropagation()}
      onKeyDown={onKeyDown}
    >
      <div
        ref={panel}
        className="glass-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        style={width ? { width } : undefined}
      >
        <div className="glass-modal-head">
          {title && <div className="glass-modal-title" id={titleId}>{title}</div>}
          <button type="button" className="glass-modal-close" aria-label="Close" onClick={onClose}>✕</button>
        </div>
        <div className="glass-modal-body">{children}</div>
      </div>
    </div>,
    document.body,
  );
}
