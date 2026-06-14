// Verify every registry tweak in the UI panels passes the backend `apply_registry`
// allowlist, so none is silently rejected. Run repeatedly to confirm stability.
import fs from 'fs';
import path from 'path';

const root = path.resolve(process.argv[2] ?? 'src');
const files = ['panels/FpsBoost.tsx', 'panels/RegistryEditor.tsx', 'panels/SystemTweaks.tsx'];

// Mirrors apply_registry / read_registry in src-tauri/src/main.rs
const ALLOW = [
  'HKCU:\\',
  'HKLM:\\SYSTEM\\CurrentControlSet',
  'HKLM:\\SOFTWARE\\Policies',
  'HKLM:\\SOFTWARE\\Microsoft\\Windows',
];
const okPath = (k) => ALLOW.some((p) => k.startsWith(p));

let totalKeys = 0;
let rejected = 0;

for (const rel of files) {
  const f = path.join(root, rel);
  if (!fs.existsSync(f)) {
    console.log(`-- ${rel}: (missing, skipped)`);
    continue;
  }
  // Read source, then un-escape TS string-literal backslashes (\\ -> \) so the
  // extracted key equals the runtime value the backend actually receives.
  const unesc = (s) => s.replace(/\\\\/g, '\\');
  const src = fs.readFileSync(f, 'utf8');

  // Resolve simple top-level const string vars (e.g. MMPROF, GAMES).
  const vars = {};
  for (const m of src.matchAll(/const\s+(\w+)\s*=\s*[`'"]([^`'"]+)[`'"]/g)) vars[m[1]] = unesc(m[2]);
  // Second pass so a var defined via ${OTHER} resolves.
  const resolve = (s) => s.replace(/\$\{(\w+)\}/g, (_, n) => vars[n] ?? '${' + n + '}');
  for (const k of Object.keys(vars)) vars[k] = resolve(vars[k]);

  const keys = [];
  // key: 'literal'  or  key: `template`
  for (const m of src.matchAll(/key:\s*[`'"]([^`'"]+)[`'"]/g)) keys.push(resolve(unesc(m[1])));
  // key: VAR  (bare identifier)
  for (const m of src.matchAll(/key:\s*([A-Za-z_]\w*)\b/g)) if (vars[m[1]]) keys.push(vars[m[1]]);

  const uniq = [...new Set(keys)];
  const bad = uniq.filter((k) => !okPath(k));
  totalKeys += uniq.length;
  rejected += bad.length;
  console.log(`-- ${rel}: ${uniq.length} unique keys, ${bad.length} outside allowlist`);
  for (const k of bad) console.log(`     REJECTED: ${k}`);
}

console.log(`== TOTAL: ${totalKeys} keys, ${rejected} rejected ==`);
process.exit(rejected === 0 ? 0 : 1);
