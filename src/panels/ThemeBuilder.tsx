// Theme Builder (v3). Live accent customization — pick a preset or a custom
// colour and the whole UI re-themes instantly via the --accent* CSS variables
// (persisted + re-applied on boot). Plus short pointers for theming the rest of
// the Windows desktop (Wallpaper Engine, MyDockFinder, Rainmeter, Windhawk).
import { useState } from 'react';
import { Check, Eye, Image, LayoutDashboard, Monitor, Palette, PanelBottom, Pipette, Puzzle, RotateCcw, SwatchBook, type LucideIcon } from 'lucide-react';
import { applyAccent, currentAccent, PRESETS } from '../theme';
import { showNotif } from '../ui/notify';
import { Switch } from '../components/Controls';

const DEFAULT = PRESETS[0]; // Signal Blue #6ea8fe

const DESKTOP: { name: string; source: string; free: boolean; desc: string }[] = [
  { name: 'Wallpaper Engine', source: 'Steam only · paid', free: false, desc: 'Live, animated wallpapers from the Steam Workshop. Not on winget, so buy it on Steam. Set it to pause on battery and when a game is fullscreen so it never costs FPS.' },
  { name: 'MyDockFinder', source: 'Steam only', free: false, desc: 'A macOS-style Dock and top menu bar. Not on winget — install from Steam, then right-click the Dock to set size and pinned apps.' },
  { name: 'Rainmeter', source: 'free · DeBloater', free: true, desc: 'Desktop widgets (clocks, CPU/RAM/GPU meters, music controls). Install from DeBloater, App installer, Customization; load a skin suite such as Mond or JaxCore (.rmskin). Most skins take an accent colour in their .ini.' },
  { name: 'Windhawk', source: 'free · DeBloater', free: true, desc: 'A mod marketplace for Windows itself — old taskbar, Start menu and Explorer tweaks, toggled live. Install from DeBloater; enable one mod at a time so it is easy to back out.' },
];

const DESKTOP_ICONS: Record<string, LucideIcon> = {
  'Wallpaper Engine': Image, MyDockFinder: PanelBottom, Rainmeter: LayoutDashboard, Windhawk: Puzzle,
};

export function ThemeBuilder() {
  const [accent, setAccent] = useState(currentAccent());
  const [demo, setDemo] = useState(true);

  const pick = (hex: string) => { setAccent(hex); applyAccent(hex); };
  const reset = () => { pick(DEFAULT.hex); showNotif(`Theme reset to ${DEFAULT.name}`, '✓'); };
  const isActive = (hex: string) => accent.toLowerCase() === hex.toLowerCase();

  return (
    <>
      <div className="page-header">
        <div className="page-title">Theme Builder</div>
        <div className="page-sub">Recolour GridLock live. The accent is saved and re-applied on every launch.</div>
      </div>

      <div className="card mb8">
        <div className="card-title">
          <Palette aria-hidden strokeWidth={1.75} />
          Accent colour
          <button type="button" className="btn btn-quiet" onClick={reset} disabled={isActive(DEFAULT.hex)}>
            <RotateCcw aria-hidden strokeWidth={1.75} /> Reset to default
          </button>
        </div>

        <div className="sec-item">
          <span className="sec-icon"><SwatchBook size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">Presets</div>
            <div className="sec-desc">Tuned for the graphite surfaces — text in the accent stays readable.</div>
          </div>
          <div className="opt-swatches" role="group" aria-label="Accent presets">
            {PRESETS.map((p) => (
              <button
                type="button"
                key={p.id}
                onClick={() => pick(p.hex)}
                title={`${p.name} ${p.hex}`}
                aria-label={`${p.name} accent`}
                aria-pressed={isActive(p.hex)}
                className={`btn-reset color-swatch opt-swatch${isActive(p.hex) ? ' active' : ''}`}
                style={{ background: p.hex }}
              >
                {isActive(p.hex) && <Check aria-hidden size={14} strokeWidth={2.25} />}
              </button>
            ))}
          </div>
        </div>

        <div className="sec-item">
          <span className="sec-icon"><Pipette size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">Custom colour</div>
            <div className="sec-desc">Any hex colour. Mid-luminance colours work best on dark surfaces.</div>
          </div>
          <span className="num opt-hex">{accent}</span>
          <input type="color" className="opt-color" aria-label="Custom accent colour" value={accent} onChange={(e) => pick(e.target.value)} />
        </div>

        <div className="sec-item">
          <span className="sec-icon"><Eye size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">Preview</div>
            <div className="sec-desc">How the accent reads on controls and state.</div>
          </div>
          <div className="flex-gap8">
            <span className="sec-badge badge-blue">selected</span>
            <span className="sec-badge badge-ok">on</span>
            <Switch label="Preview switch" checked={demo} onChange={setDemo} />
            <button type="button" className="btn btn-ghost">Secondary</button>
            <button type="button" className="btn btn-primary">Primary</button>
          </div>
        </div>
      </div>

      <div className="card">
        <div className="card-title"><Monitor aria-hidden strokeWidth={1.75} />Theming the rest of Windows<span className="meta">third-party</span></div>
        <div className="opt-card-sub">
          GridLock only themes itself. These trusted apps cover the desktop; none touch anti-cheat, and all can be turned off any time.
        </div>
        {DESKTOP.map((d) => (
          <div className="sec-item" key={d.name}>
            <span className="sec-icon">{(() => { const Icon = DESKTOP_ICONS[d.name] ?? Monitor; return <Icon size={16} strokeWidth={1.75} aria-hidden />; })()}</span>
            <div className="sec-text">
              <div className="sec-name">{d.name}</div>
              <div className="sec-desc">{d.desc}</div>
            </div>
            <span className={`sec-badge ${d.free ? 'badge-ok' : 'badge-neutral'}`}>{d.source}</span>
          </div>
        ))}
      </div>
    </>
  );
}
