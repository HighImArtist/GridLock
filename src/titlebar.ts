// Native window controls (Tauri v2). close = hide-to-tray (matches the Rust
// on_window_event behaviour), min, and toggle-maximize.
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { isTauri } from './ipc';

export function initTitlebar(): void {
  if (!isTauri()) return;
  const win = getCurrentWebviewWindow();
  document.querySelector('.dot.close')?.addEventListener('click', () => void win.hide());
  document.querySelector('.dot.min')?.addEventListener('click', () => void win.minimize());
  document.querySelector('.dot.max')?.addEventListener('click', () => void win.toggleMaximize());
}
