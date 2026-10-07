// The one list of panels: id, title, group, icon, and whether it applies to this
// machine. App (routing + titles), the sidebar and the command palette all read
// it, so a panel can never be named or grouped differently in two places.
import type { ComponentType } from 'react';
import {
  Activity, CircuitBoard, Cpu, FileCode2, FileSearch, Gamepad2, Gauge, History,
  LayoutGrid, Monitor, Network, PackageMinus, Palette, ShieldCheck, SlidersHorizontal,
  Waypoints, Wifi, Wrench, type LucideProps,
} from 'lucide-react';
import type { Capabilities } from '../types';

export interface NavPanel {
  id: string;
  title: string;
  icon: ComponentType<LucideProps>;
  /** Extra words the palette matches on. */
  keywords?: string;
  /** Hidden once we KNOW it doesn't apply; unknown capabilities keep it. */
  applies?: (c: Capabilities) => boolean;
}

export interface NavGroup { label: string; items: NavPanel[] }

export const NAV: NavGroup[] = [
  {
    label: 'Overview',
    items: [
      { id: 'dashboard', title: 'Dashboard', icon: LayoutGrid, keywords: 'home overview status' },
      { id: 'sysmon', title: 'System Monitor', icon: Activity, keywords: 'processes task manager cpu ram kill' },
    ],
  },
  {
    label: 'Security',
    items: [
      { id: 'security', title: 'Security Center', icon: ShieldCheck, keywords: 'defender firewall virustotal scan kill switch' },
      { id: 'exe', title: 'EXE Interceptor', icon: FileSearch, keywords: 'downloads scanner signature policy guard wdac' },
      { id: 'vpn', title: 'VPN Manager', icon: Network, keywords: 'wireguard tunnel kill switch' },
    ],
  },
  {
    label: 'Hardware',
    items: [
      { id: 'overclock', title: 'Overclock Suite', icon: Gauge, keywords: 'gpu clock power limit fan profile' },
      { id: 'nvidia', title: 'NVIDIA Optimizer', icon: CircuitBoard, keywords: 'gpu driver 3d settings latency', applies: (c) => c.has_nvidia },
      { id: 'amd', title: 'AMD Optimizer', icon: Cpu, keywords: 'ryzen ulps core parking', applies: (c) => c.cpu_is_amd || c.has_amd },
      { id: 'display', title: 'Display & Monitors', icon: Monitor, keywords: 'resolution refresh hz hdr gamma primary' },
      { id: 'msimode', title: 'MSI / IRQ Affinity', icon: Waypoints, keywords: 'interrupt msi affinity latency' },
    ],
  },
  {
    label: 'Optimization',
    items: [
      { id: 'tweaks', title: 'System Tweaks', icon: SlidersHorizontal, keywords: 'privacy windows settings' },
      { id: 'restore', title: 'Restore Points', icon: History, keywords: 'undo revert backup watchdog' },
      { id: 'registry', title: 'Registry Editor', icon: FileCode2, keywords: 'registry keys' },
      { id: 'latency', title: 'Network & Latency', icon: Wifi, keywords: 'ping bufferbloat lag sqm wifi ethernet speed test jitter' },
      { id: 'fps', title: 'Game FPS Boost', icon: Gamepad2, keywords: 'gaming performance game mode hags' },
      { id: 'debloat', title: 'DeBloater', icon: PackageMinus, keywords: 'remove apps uninstall winget' },
    ],
  },
  {
    label: 'Repair',
    items: [
      { id: 'troubleshoot', title: 'Troubleshooter', icon: Wrench, keywords: 'sfc dism chkdsk network reset windows update drivers driver updates blue screen bsod crash diagnose health' },
      { id: 'theme', title: 'Theme Builder', icon: Palette, keywords: 'accent colour color' },
    ],
  },
];

export const PANEL_LIST: NavPanel[] = NAV.flatMap((g) => g.items);
export const panelById = (id: string): NavPanel | undefined => PANEL_LIST.find((p) => p.id === id);
export const titleOf = (id: string): string => panelById(id)?.title ?? id;
