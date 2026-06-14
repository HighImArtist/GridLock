// Shared registry-tweak data model for System Tweaks, Registry Editor and Game
// FPS Boost. Each tweak is a real `apply_registry` write (backend allowlist:
// HKCU + HKLM CurrentControlSet/Policies/Microsoft\Windows) with a
// `read_registry` round-trip so the ON/OFF badge reflects reality. Multi-value
// tweaks carry companion writes in also_on/also_off. The rendering + apply logic
// lives in the React <TweakRows> component (src/components/TweakRows.tsx).
export interface RegWrite {
  key: string;
  value_name: string;
  value: string;
  kind: 'dword' | 'string';
}

export interface RegTweak {
  id: string;
  name: string;
  desc: string;
  key: string;
  value_name: string;
  on: { value: string; kind: 'dword' | 'string' };
  off: { value: string; kind: 'dword' | 'string' };
  also_on?: RegWrite[];   // companion values written alongside the primary
  also_off?: RegWrite[];
  reboot?: boolean;
  relog?: boolean;        // needs sign out/in (Explorer-scoped settings)
}

export type TweakState = 'on' | 'off' | 'default';
