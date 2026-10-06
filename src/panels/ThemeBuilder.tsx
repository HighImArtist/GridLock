// Theme Builder (v3). Live accent customization — pick a preset or a custom
// colour and the whole UI re-themes instantly via the --accent* CSS variables
// (persisted + re-applied on boot). Plus a short, friendly guide to taking
// Windows customization further with Wallpaper Engine and Rainmeter.
import { useState } from 'react';
import { applyAccent, currentAccent, PRESETS } from '../theme';
import { showNotif } from '../ui/notify';

export function ThemeBuilder() {
  const [accent, setAccent] = useState(currentAccent());

  const pick = (hex: string) => { setAccent(hex); applyAccent(hex); };
  const reset = () => { pick('#3498db'); showNotif('Theme reset to Electric Blue', '✓'); };

  return (
    <>
      <div className="page-header">
        <div className="page-title">Theme Builder</div>
        <div className="page-sub">Recolour GridLock live, and level up your whole Windows desktop</div>
      </div>

      <div className="card mb8">
        <div className="card-title">Accent Colour</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 12, lineHeight: 1.6 }}>
          Pick an accent and the entire app — buttons, gauges, highlights, the sidebar edge — recolours instantly. Your choice is saved
          and re-applied every launch.
        </div>

        <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', marginBottom: 16 }}>
          {PRESETS.map((p) => (
            <button
              type="button"
              key={p.id}
              onClick={() => pick(p.hex)}
              title={p.name}
              aria-label={`${p.name} accent`}
              aria-pressed={accent.toLowerCase() === p.hex.toLowerCase()}
              className="btn-reset"
              style={{
                width: 38, height: 38, borderRadius: 10, cursor: 'pointer',
                background: p.hex,
                border: accent.toLowerCase() === p.hex.toLowerCase() ? '2px solid var(--text)' : '2px solid transparent',
                boxShadow: accent.toLowerCase() === p.hex.toLowerCase() ? `0 0 14px -2px ${p.hex}` : 'none',
                transition: 'transform 0.12s, box-shadow 0.15s',
              }}
            />
          ))}
        </div>

        <div style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap' }}>
          <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12, color: 'var(--text2)' }}>
            Custom
            <input type="color" value={accent} onChange={(e) => pick(e.target.value)}
              style={{ width: 40, height: 30, border: '0.5px solid var(--border2)', borderRadius: 6, background: 'var(--bg3)', cursor: 'pointer', padding: 2 }} />
          </label>
          <span style={{ fontFamily: 'var(--mono)', fontSize: 12, color: 'var(--text)' }}>{accent}</span>
          <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={reset}>↩ Reset to default</button>
        </div>

        <div style={{ marginTop: 16, display: 'flex', gap: 10, flexWrap: 'wrap' }}>
          <button className="btn btn-primary">Primary button</button>
          <button className="btn btn-success">Success</button>
          <span className="sec-badge badge-ok">OK</span>
          <span className="sec-badge" style={{ background: 'color-mix(in srgb, var(--accent) 18%, transparent)', color: 'var(--accent)', border: '0.5px solid var(--accent)' }}>ACCENT</span>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">🎨 Go Further: Windows Desktop Customization</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 12, lineHeight: 1.6 }}>
          GridLock themes itself. To theme your <b>whole desktop</b> — animated wallpapers, clocks, system-stat widgets — two trusted
          third-party apps pair perfectly. Both are on the DeBloater → App Installer's wishlist, or grab them from their official sources.
        </div>

        <div className="sec-item">
          <div className="sec-icon ok">🌊</div>
          <div className="sec-text">
            <div className="sec-name">Wallpaper Engine <span style={{ color: 'var(--orange)', fontWeight: 400, fontSize: 11 }}>· Steam only (paid, ~$4)</span></div>
            <div className="sec-desc" style={{ lineHeight: 1.6 }}>
              Live, animated wallpapers (video, scenes, even interactive ones). <b>Only available through Steam</b> — it isn't on winget,
              so it can't be installed from the App Installer. <b>How:</b> buy it on Steam → open it → pick a wallpaper from the Workshop →
              applies instantly. <b>Tip:</b> set it to pause on battery / when a game is fullscreen so it never costs FPS. Match a
              wallpaper's colour to the accent you picked above.
            </div>
          </div>
        </div>

        <div className="sec-item">
          <div className="sec-icon ok">🍎</div>
          <div className="sec-text">
            <div className="sec-name">MyDockFinder <span style={{ color: 'var(--orange)', fontWeight: 400, fontSize: 11 }}>· Steam only</span></div>
            <div className="sec-desc" style={{ lineHeight: 1.6 }}>
              Turns Windows into a <b>macOS-style desktop</b> — a bottom Dock with magnify animation plus a top menu bar.
              <b> Only available through Steam</b> (not on winget). <b>How:</b> install from Steam → it launches a Dock at the bottom of
              your screen → right-click the Dock → settings to tweak size, blur and which apps are pinned. Pairs well with a macOS-style
              Wallpaper Engine background.
            </div>
          </div>
        </div>

        <div className="sec-item">
          <div className="sec-icon ok">📊</div>
          <div className="sec-text">
            <div className="sec-name">Rainmeter <span style={{ color: 'var(--green)', fontWeight: 400, fontSize: 11 }}>· free · installable from DeBloater</span></div>
            <div className="sec-desc" style={{ lineHeight: 1.6 }}>
              Desktop widgets ("skins") — clocks, CPU/RAM/GPU meters, music controls, calendars — placed right on your wallpaper.
              Install it from <b>DeBloater → App Installer → Customization</b>. Then download a skin suite (try
              <span style={{ fontFamily: 'var(--mono)' }}> Mond</span> or <span style={{ fontFamily: 'var(--mono)' }}>JaxCore</span> from
              DeviantArt) → double-click the <span style={{ fontFamily: 'var(--mono)' }}>.rmskin</span> → right-click a skin → <i>Load</i>,
              then drag to position. Most skins let you edit their accent colour in the <span style={{ fontFamily: 'var(--mono)' }}>.ini</span> to match GridLock.
            </div>
          </div>
        </div>

        <div className="sec-item">
          <div className="sec-icon ok">🪟</div>
          <div className="sec-text">
            <div className="sec-name">Windhawk <span style={{ color: 'var(--green)', fontWeight: 400, fontSize: 11 }}>· free · installable from DeBloater</span></div>
            <div className="sec-desc" style={{ lineHeight: 1.6 }}>
              The "mod marketplace" for Windows itself — restore the old taskbar, tweak the Start menu, recolour title bars, fix Explorer
              annoyances, and hundreds more. Install it from <b>DeBloater → App Installer → Customization</b>, open it, browse the mod
              library and toggle mods on/off live. <b>Tip:</b> read each mod's notes — a few touch the taskbar/Explorer, so enable one at a
              time so it's easy to back out.
            </div>
          </div>
        </div>

        <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 10, lineHeight: 1.6 }}>
          All safe to run alongside GridLock and games — none touch anti-cheat. Rainmeter and the Dock are purely cosmetic; Wallpaper
          Engine only renders your background; Windhawk mods are reversible (toggle off any time).
        </div>
      </div>
    </>
  );
}
