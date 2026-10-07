// App identity tiles for the installer / debloat lists. Third-party apps show
// their real logo (simple-icons, CC0 SVG paths — only the ones imported here are
// bundled). Microsoft's logos aren't distributable in that set, so Microsoft
// apps (and anything unknown) get a line icon that says what the app does.
// Logos render in their brand colour unless it's too dark to read on graphite.
import type { ComponentType } from 'react';
import {
  siBitwarden, siBrave, siDiscord, siDotnet, siEa, siEpicgames, siFirefoxbrowser, siGooglechrome,
  siMullvad, siNotepadplusplus, siQbittorrent, siRainmeter, siSignal, siSpotify, siSteam,
  siUbisoft, siVencord, siWireguard, type SimpleIcon,
} from 'simple-icons';
import {
  AppWindow, BrickWall, Box, CalendarDays, Camera, Clapperboard, CloudSun, CodeXml, Eraser, EyeOff,
  Film, Gamepad2, Glasses, Headset, LayoutGrid, LifeBuoy, Lightbulb, ListTodo, Mail, Map,
  MessageSquareWarning, MessagesSquare, Mic, Music, Newspaper, Package, Paintbrush, Phone, Puzzle,
  Smartphone, Spade, StickyNote, Users, Workflow, type LucideProps,
} from 'lucide-react';

type Glyph = { brand: SimpleIcon } | { line: ComponentType<LucideProps> };

// Keys: installer ids (debloat CATALOG + System Tweaks APPS) and the Appx
// package names of the removable catalog.
const GLYPHS: Record<string, Glyph> = {
  // Installer — brands
  discord: { brand: siDiscord }, vencord: { brand: siVencord }, signal: { brand: siSignal },
  epic: { brand: siEpicgames }, ubisoft: { brand: siUbisoft }, ea: { brand: siEa },
  qbittorrent: { brand: siQbittorrent }, firefox: { brand: siFirefoxbrowser }, chrome: { brand: siGooglechrome },
  wireguard: { brand: siWireguard }, notepadpp: { brand: siNotepadplusplus }, rainmeter: { brand: siRainmeter },
  brave: { brand: siBrave }, mullvad: { brand: siMullvad }, steam: { brand: siSteam },
  spotify: { brand: siSpotify }, bitwarden: { brand: siBitwarden },
  dotnet8: { brand: siDotnet }, dotnet6: { brand: siDotnet },
  // Installer — no distributable logo
  vs2022community: { line: CodeXml }, vs2022pro: { line: CodeXml }, vs2022ent: { line: CodeXml },
  vs2019community: { line: CodeXml }, vscode: { line: CodeXml },
  vcredist64: { line: Package }, vcredist86: { line: Package }, vcredist2013: { line: Package },
  vcredist2012: { line: Package }, vcredist2010: { line: Package }, vcredist2008: { line: Package },
  ddu: { line: Eraser }, windhawk: { line: Puzzle }, simplewall: { line: BrickWall }, shutup10: { line: EyeOff },
  // Removable Microsoft apps
  MSTeams: { line: MessagesSquare }, MicrosoftTeams: { line: MessagesSquare },
  'Microsoft.MicrosoftSolitaireCollection': { line: Spade },
  'Microsoft.BingNews': { line: Newspaper }, 'Microsoft.BingWeather': { line: CloudSun },
  'Microsoft.SkypeApp': { line: Phone }, 'Microsoft.WindowsMaps': { line: Map },
  'Microsoft.People': { line: Users }, 'Microsoft.GetHelp': { line: LifeBuoy },
  'Microsoft.Getstarted': { line: Lightbulb }, 'Microsoft.Todos': { line: ListTodo },
  'Microsoft.PowerAutomateDesktop': { line: Workflow }, 'Microsoft.WindowsFeedbackHub': { line: MessageSquareWarning },
  'Microsoft.Microsoft3DViewer': { line: Box }, 'Microsoft.MixedReality.Portal': { line: Glasses },
  'Clipchamp.Clipchamp': { line: Clapperboard }, 'Microsoft.MicrosoftOfficeHub': { line: LayoutGrid },
  'Microsoft.OutlookForWindows': { line: Mail }, 'Microsoft.549981C3F5F10': { line: Mic },
  'Microsoft.Paint': { line: Paintbrush }, 'Microsoft.WindowsCamera': { line: Camera },
  'Microsoft.ZuneMusic': { line: Music }, 'Microsoft.ZuneVideo': { line: Film },
  'microsoft.windowscommunicationsapps': { line: CalendarDays }, 'Microsoft.YourPhone': { line: Smartphone },
  'Microsoft.MicrosoftStickyNotes': { line: StickyNote }, 'Microsoft.GamingApp': { line: Gamepad2 },
  'Microsoft.Windows.DevHome': { line: CodeXml }, 'MicrosoftCorporationII.QuickAssist': { line: Headset },
};

// Brand colour on the tile (#1b1d22): near-black/very deep marks (Steam, EA,
// Ubisoft, Epic, .NET, Mullvad) are drawn in ink; mid-dark ones are lightened
// to ≥4.5:1 so no logo vanishes on graphite.
const lum = (rgb: number[]) => {
  const [r, g, b] = rgb.map((v) => { const c = v / 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const TILE = lum([0x1b, 0x1d, 0x22]);
function legible(hex: string): string {
  const n = parseInt(hex, 16);
  let rgb = [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  // Near-black marks read best as ink, the way dark-mode stores draw them.
  if ((lum(rgb) + 0.05) / (TILE + 0.05) < 2) return 'var(--text)';
  for (let i = 0; i < 12 && (lum(rgb) + 0.05) / (TILE + 0.05) < 4.5; i++) {
    rgb = rgb.map((v) => v + (255 - v) * 0.15);
  }
  return `rgb(${rgb.map(Math.round).join(',')})`;
}

/** 28px tile with the app's logo (or a line icon). Decorative: the row names the app. */
export function AppIcon({ id }: { id: string }) {
  const g = GLYPHS[id];
  if (g && 'brand' in g) {
    return (
      <span className="app-icon" aria-hidden>
        <svg viewBox="0 0 24 24" width="16" height="16" fill={legible(g.brand.hex)}><path d={g.brand.path} /></svg>
      </span>
    );
  }
  const Line = g && 'line' in g ? g.line : AppWindow;
  return (
    <span className="app-icon" aria-hidden>
      <Line size={16} strokeWidth={1.75} />
    </span>
  );
}
