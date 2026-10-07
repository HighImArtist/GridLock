// App identity tiles for the installer / debloat lists. Third-party apps show
// their real logo (simple-icons, CC0 SVG paths — only the ones imported here are
// bundled). Microsoft's logos aren't distributable in that set, so Microsoft
// apps (and anything unknown) get a line icon that says what the app does.
// Logos render in their brand colour unless it's too dark to read on graphite.
import type { ComponentType } from 'react';
import {
  si1password, si7zip, siAdobeacrobatreader, siAudacity, siAutohotkey, siBattledotnet, siBitwarden, siBlender,
  siBrave, siBruno, siCloudflare, siCmake, siDiscord, siDocker, siDotnet, siDropbox, siEa, siElement, siEpicgames,
  siFirefoxbrowser, siFoobar2000, siGimp, siGit, siGithub, siGo, siGogdotcom, siGooglechrome, siGoogledrive,
  siItchdotio, siJellyfin, siJetbrains, siJoplin, siKeepassxc, siKodi, siLibreoffice, siLibrewolf, siModrinth,
  siMpv, siMsi, siMullvad, siNeovim, siNextcloud, siNodedotjs, siNotepadplusplus, siNvidia, siObsidian,
  siObsstudio, siOnlyoffice, siOpenvpn, siPlex, siPnpm, siPostman, siProton, siProtondrive, siProtonmail,
  siProtonvpn, siPython, siQbittorrent, siRainmeter, siRoblox, siRust, siSharex, siSignal, siSlack, siSpotify,
  siSteam, siSublimetext, siTailscale, siTeamspeak, siTelegram, siThunderbird, siTorbrowser, siUbisoft,
  siUnity, siUv, siVencord, siVivaldi, siVlcmediaplayer, siVscodium, siWireguard, siWireshark, siZedindustries,
  siZoom, siZotero, siClaude, siOpenai, siSst, siGooglegemini, siLogitechg, siPlaystation, siDeno, siLinux,
  siFfmpeg, siWhatsapp, siIcloud, siTeamviewer, siMalwarebytes, siKde, type SimpleIcon,
} from 'simple-icons';
import {
  Activity, AlarmClock, AudioLines, Bot, BrainCircuit, Download, Joystick, Layers, Mountain, Wand2, Wallpaper, AppWindow, ArrowUpWideNarrow, BookOpen, BrickWall, Box, Calculator, CalendarDays,
  Camera, Cast, ChartPie, CircuitBoard, Clapperboard, CloudSun, CodeXml, Cpu, Eraser, EyeOff, FileArchive,
  FileStack, FileText, Film, FolderOpen, Gamepad2, Gauge, Glasses, Globe, HardDrive, Headset, Image, Images,
  LayoutDashboard, LayoutGrid, LayoutPanelLeft, Library, LifeBuoy, Lightbulb, ListTodo, ListTree, Mail, Map,
  MessageSquareWarning, MessagesSquare, Mic, MicVocal, MonitorPlay, MonitorSmartphone, Music, Network, Newspaper,
  Package, PackageCheck, PackageMinus, PackageSearch, Paintbrush, Palette, PanelBottom, Phone, Pickaxe, Play,
  Puzzle, Rocket, ScanEye, ScanLine, ScanSearch, ScrollText, Search, Send, Smartphone, Spade, SquareMenu,
  SquareTerminal, StickyNote, Sun, SunMoon, Terminal, Thermometer, Timer, Usb, Users, Volume2, Workflow, Wrench,
  type LucideProps,
} from 'lucide-react';

type Glyph = { brand: SimpleIcon } | { line: ComponentType<LucideProps> };
const B = (brand: SimpleIcon): Glyph => ({ brand });
const L = (line: ComponentType<LucideProps>): Glyph => ({ line });

// Keys: installer ids (debloat CATALOG + System Tweaks APPS) and the Appx
// package names of the removable catalog (a Rust unit test in debloat.rs checks
// every catalog entry has one). A brand logo only where simple-icons
// ships that exact brand (no look-alikes); everything else gets a line icon.
const GLYPHS: Record<string, Glyph> = {
  // From the user's own setup
  claude: B(siClaude), claudecode: B(siClaude), chatgpt: B(siOpenai), codexcli: B(siOpenai), codexapp: B(siOpenai),
  opencode: B(siSst), opencodedesktop: B(siSst), t3code: L(Bot), gemini: B(siGooglegemini), lmstudio: L(BrainCircuit),
  llamacpp: L(BrainCircuit), wisprflow: L(MicVocal), herdr: L(SquareTerminal), munderdifflin: L(Users),
  vsbuildtools: L(Wrench), deno: B(siDeno), python312: B(siPython), pymanager: B(siPython), rustup: B(siRust),
  wsl: B(siLinux), innosetup: L(PackageCheck), jq: L(Terminal), ripgrep: L(Search), ffmpeg: B(siFfmpeg),
  winsdk: L(CodeXml), superfile: L(FolderOpen), ghub: B(siLogitechg), psaccessories: B(siPlaystation),
  hidhide: L(EyeOff), vigembus: L(Joystick), wand: L(Wand2), flowlauncher: L(Search), dwmblurglass: L(Layers),
  voicemeeter: L(AudioLines), voicemeeterbanana: L(AudioLines), voicemeeterpotato: L(AudioLines),
  whatsapp: B(siWhatsapp), outlook: L(Mail), icloud: B(siIcloud), teamviewer: B(siTeamviewer),
  malwarebytes: B(siMalwarebytes), edge: L(Globe), fdm: L(Download), filelight: B(siKde),
  wallpaperengine: L(Wallpaper), mydockfinder: L(PanelBottom), dsx: B(siPlaystation),
  palworld: L(Gamepad2), enshrouded: L(Mountain), fallout76: L(Gamepad2), zomboid: L(Gamepad2),
  deadisland2: L(Gamepad2), conanexiles: L(Gamepad2), lordsofthefallen: L(Gamepad2), chernobylite: L(Gamepad2),
  sonsoftheforest: L(Gamepad2), thelongdark: L(Gamepad2), schedule1: L(Gamepad2), shiftatmidnight: L(Gamepad2),
  aniimo: L(Gamepad2), explorerblurmica: L(Layers), uxthemepatcher: L(Palette), letsview: L(Cast),
  // Browsers
  brave: B(siBrave), chrome: B(siGooglechrome), firefox: B(siFirefoxbrowser), librewolf: B(siLibrewolf),
  vivaldi: B(siVivaldi), waterfox: L(Globe), zen: L(Globe), torbrowser: B(siTorbrowser),
  mullvadbrowser: B(siMullvad), ungoogled: L(Globe),
  // Communication
  discord: B(siDiscord), vesktop: B(siVencord), signal: B(siSignal), telegram: B(siTelegram),
  element: B(siElement), slack: B(siSlack), teams: L(MessagesSquare), zoom: B(siZoom),
  teamspeak: B(siTeamspeak), thunderbird: B(siThunderbird), protonmail: B(siProtonmail),
  // Gaming
  steam: B(siSteam), epic: B(siEpicgames), ubisoft: B(siUbisoft), ea: B(siEa), battlenet: B(siBattledotnet),
  gog: B(siGogdotcom), heroic: L(Gamepad2), playnite: L(Library), itch: B(siItchdotio), prism: L(Pickaxe),
  modrinth: B(siModrinth), roblox: B(siRoblox), geforcenow: B(siNvidia), moonlight: L(MonitorPlay),
  sunshine: L(Sun), parsec: L(Cast),
  // Security & Privacy
  bitwarden: B(siBitwarden), keepassxc: B(siKeepassxc), onepassword: B(si1password), protonpass: B(siProton),
  mullvad: B(siMullvad), protonvpn: B(siProtonvpn), wireguard: B(siWireguard), openvpn: B(siOpenvpn),
  warp: B(siCloudflare), tailscale: B(siTailscale), simplewall: L(BrickWall), wireshark: B(siWireshark),
  shutup10: L(EyeOff),
  // Utilities
  '7zip': B(si7zip), nanazip: L(FileArchive), everything: L(Search), files: L(FolderOpen), wiztree: L(ChartPie),
  bcuninstaller: L(PackageMinus), unigetui: L(PackageSearch), autohotkey: B(siAutohotkey), flux: L(SunMoon),
  localsend: L(Send), dropbox: B(siDropbox), googledrive: B(siGoogledrive), nextcloud: B(siNextcloud),
  protondrive: B(siProtondrive), rufus: L(Usb), ventoy: L(Usb), glazewm: L(LayoutPanelLeft),
  policyplus: L(ScrollText), qbittorrent: B(siQbittorrent), notepadpp: B(siNotepadplusplus),
  // Hardware & Diagnostics
  cpuz: L(Cpu), gpuz: L(CircuitBoard), hwinfo: L(Activity), hwmonitor: L(Thermometer),
  crystaldiskinfo: L(HardDrive), crystaldiskmark: L(Gauge), cinebench: L(Timer), afterburner: B(siMsi),
  ddu: L(Eraser), nvcleanstall: L(PackageCheck), processlasso: L(ArrowUpWideNarrow), systeminformer: L(ScanSearch),
  // Multimedia
  vlc: B(siVlcmediaplayer), mpv: B(siMpv), mpchc: L(Play), obs: B(siObsstudio), sharex: B(siSharex),
  audacity: B(siAudacity), handbrake: L(Clapperboard), gimp: B(siGimp), paintnet: L(Palette),
  blender: B(siBlender), imageglass: L(Image), irfanview: L(Images), foobar2000: B(siFoobar2000),
  eartrumpet: L(Volume2), calibre: L(BookOpen), jellyfinmp: B(siJellyfin), kodi: B(siKodi), plex: B(siPlex),
  spotify: B(siSpotify),
  // Documents
  libreoffice: B(siLibreoffice), onlyoffice: B(siOnlyoffice), acrobat: B(siAdobeacrobatreader),
  sumatrapdf: L(FileText), pdf24: L(FileText), pdfsam: L(FileStack), obsidian: B(siObsidian),
  joplin: B(siJoplin), zotero: B(siZotero), naps2: L(ScanLine),
  // Development
  vscode: L(CodeXml), vscodium: B(siVscodium), vs2026community: L(CodeXml), vs2022community: L(CodeXml),
  vs2022pro: L(CodeXml), vs2022ent: L(CodeXml), vs2019community: L(CodeXml), git: B(siGit),
  githubdesktop: B(siGithub), githubcli: B(siGithub), nodelts: B(siNodedotjs), pnpm: B(siPnpm),
  python: B(siPython), uv: B(siUv), rust: B(siRust), go: B(siGo), docker: B(siDocker), postman: B(siPostman),
  bruno: B(siBruno), neovim: B(siNeovim), zed: B(siZedindustries), sublime: B(siSublimetext),
  jetbrains: B(siJetbrains), cmake: B(siCmake), unityhub: B(siUnity),
  // Microsoft & Runtimes (Microsoft logos aren't in simple-icons' distributable set)
  vcredist64: L(Package), vcredist86: L(Package), vcredist2013: L(Package), vcredist2012: L(Package),
  vcredist2010: L(Package), vcredist2008: L(Package),
  dotnet10: B(siDotnet), dotnet9: B(siDotnet), dotnet8: B(siDotnet), dotnet6: B(siDotnet),
  powershell: L(SquareTerminal), terminal: L(Terminal), powertoys: L(Wrench), autoruns: L(Rocket),
  procexp: L(ListTree), procmon: L(ScanEye), tcpview: L(Network),
  // Customization
  rainmeter: B(siRainmeter), windhawk: L(Puzzle), translucenttb: L(PanelBottom), nilesoft: L(SquareMenu),
  // Removable Microsoft apps
  MSTeams: L(MessagesSquare), MicrosoftTeams: L(MessagesSquare),
  'Microsoft.MicrosoftSolitaireCollection': L(Spade),
  'Microsoft.BingNews': L(Newspaper), 'Microsoft.BingWeather': L(CloudSun), 'Microsoft.BingSearch': L(Search),
  'Microsoft.Copilot': L(MicVocal),
  'Microsoft.SkypeApp': L(Phone), 'Microsoft.WindowsMaps': L(Map),
  'Microsoft.People': L(Users), 'Microsoft.GetHelp': L(LifeBuoy),
  'Microsoft.Getstarted': L(Lightbulb), 'Microsoft.Todos': L(ListTodo),
  'Microsoft.PowerAutomateDesktop': L(Workflow), 'Microsoft.WindowsFeedbackHub': L(MessageSquareWarning),
  'Microsoft.Microsoft3DViewer': L(Box), 'Microsoft.MixedReality.Portal': L(Glasses),
  'Clipchamp.Clipchamp': L(Clapperboard), 'Microsoft.MicrosoftOfficeHub': L(LayoutGrid),
  'Microsoft.OutlookForWindows': L(Mail), 'Microsoft.549981C3F5F10': L(Mic),
  'Microsoft.Paint': L(Paintbrush), 'Microsoft.WindowsCamera': L(Camera),
  'Microsoft.WindowsCalculator': L(Calculator), 'Microsoft.WindowsAlarms': L(AlarmClock),
  'Microsoft.WindowsSoundRecorder': L(Mic),
  'Microsoft.ZuneMusic': L(Music), 'Microsoft.ZuneVideo': L(Film),
  'microsoft.windowscommunicationsapps': L(CalendarDays), 'Microsoft.YourPhone': L(Smartphone),
  'MicrosoftWindows.CrossDevice': L(MonitorSmartphone), 'Microsoft.StartExperiencesApp': L(LayoutDashboard),
  'Microsoft.MicrosoftStickyNotes': L(StickyNote), 'Microsoft.GamingApp': L(Gamepad2),
  'Microsoft.Windows.DevHome': L(CodeXml), 'MicrosoftCorporationII.QuickAssist': L(Headset),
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
