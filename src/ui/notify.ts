// Transient toast notification. Reads the #notif element from the shell.
let timer: number | undefined;

export function showNotif(text: string, icon = '✓'): void {
  const n = document.getElementById('notif');
  if (!n) return;
  const t = document.getElementById('notif-text');
  const i = document.getElementById('notif-icon');
  if (t) t.textContent = text;
  if (i) i.textContent = icon;
  n.classList.add('show');
  clearTimeout(timer);
  timer = window.setTimeout(() => n.classList.remove('show'), 2400);
}
