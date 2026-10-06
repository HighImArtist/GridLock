// Verify every registry key literal in the UI passes the backend registry
// allowlist, so no tweak is silently rejected with "Registry path not in allowlist".
//
//   node tools/verify-tweaks.mjs [srcDir]      (exit 1 on any violation)
//
// ALLOWED + the segment-boundary match mirror `regcore::ALLOWED` / `is_allowed`
// in src-tauri/src/regcore.rs (the single allowlist used by apply_registry /
// read_registry). The ALLOWED list is parsed straight out of regcore.rs so it
// cannot drift; the hard-coded fallback is only used if that parse fails.
// The deny-list (watchdog::is_protected_reg_write) is NOT checked here.
// Keys only known at runtime (e.g. AmdOptimizer's backend-supplied ULPS key)
// are validated by the backend itself and are out of scope for this static check.
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const root = path.resolve(process.argv[2] ?? path.join(repo, 'src'));

const FALLBACK = [
  'HKCU:\\',
  'HKLM:\\SYSTEM\\CurrentControlSet',
  'HKLM:\\SOFTWARE\\Policies',
  'HKLM:\\SOFTWARE\\Microsoft\\Windows',
  'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile',
];

function loadAllowed() {
  try {
    const rs = fs.readFileSync(path.join(repo, 'src-tauri/src/regcore.rs'), 'utf8');
    const block = rs.match(/pub const ALLOWED:[^=]*=\s*&\[([\s\S]*?)\];/);
    if (!block) throw new Error('ALLOWED not found');
    const list = [...block[1].matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1].replace(/\\\\/g, '\\'));
    if (!list.length) throw new Error('ALLOWED empty');
    return list;
  } catch (e) {
    console.log(`(could not parse regcore.rs ALLOWED: ${e.message}; using built-in mirror)`);
    return FALLBACK;
  }
}
const ALLOW = loadAllowed();

// regcore::is_allowed — prefix match that must end on a key-segment boundary,
// so `...\Microsoft\Windows` does NOT admit the sibling `...\Microsoft\Windows NT`.
const okPath = (k) =>
  ALLOW.some((p) => k.startsWith(p) && (p.endsWith('\\') || k.length === p.length || k[p.length] === '\\'));

// Self-test the boundary semantics so a regression in this script is caught too.
const selfTest = [
  ['HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion', true],
  ['HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon', false],
  ['HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile\\Tasks\\Games', true],
  ['HKLM:\\SYSTEM\\CurrentControlSetX', false],
];
for (const [k, want] of selfTest) {
  if (okPath(k) !== want) {
    console.log(`SELF-TEST FAILED: ${k} -> ${!want}`);
    process.exit(2);
  }
}

function walk(dir) {
  const out = [];
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) out.push(...walk(p));
    else if (/\.(tsx?|jsx?)$/.test(e.name)) out.push(p);
  }
  return out;
}

if (!fs.existsSync(root)) {
  console.log(`source dir not found: ${root}`);
  process.exit(2);
}

// Un-escape TS string-literal backslashes (\\ -> \) so the extracted key equals
// the runtime value the backend actually receives.
const unesc = (s) => s.replace(/\\\\/g, '\\');
let totalKeys = 0;
let rejected = 0;

for (const f of walk(root)) {
  const src = fs.readFileSync(f, 'utf8');
  // Resolve simple const string vars (e.g. MMPROF, GAMES), incl. ${OTHER} refs.
  const vars = {};
  for (const m of src.matchAll(/const\s+(\w+)\s*=\s*[`'"]([^`'"]+)[`'"]/g)) vars[m[1]] = unesc(m[2]);
  const resolve = (s) => s.replace(/\$\{(\w+)\}/g, (_, n) => vars[n] ?? '${' + n + '}');
  for (const k of Object.keys(vars)) vars[k] = resolve(vars[k]);

  const keys = [];
  for (const m of src.matchAll(/key:\s*[`'"]([^`'"]+)[`'"]/g)) keys.push(resolve(unesc(m[1])));
  for (const m of src.matchAll(/key:\s*([A-Za-z_]\w*)\b/g)) if (vars[m[1]]) keys.push(vars[m[1]]);

  const uniq = [...new Set(keys)].filter((k) => /^HK(CU|LM):/.test(k));
  if (!uniq.length) continue;
  const bad = uniq.filter((k) => !okPath(k));
  totalKeys += uniq.length;
  rejected += bad.length;
  console.log(`-- ${path.relative(root, f)}: ${uniq.length} unique keys, ${bad.length} outside allowlist`);
  for (const k of bad) console.log(`     REJECTED: ${k}`);
}

console.log(`== TOTAL: ${totalKeys} keys, ${rejected} rejected (allowlist: ${ALLOW.length} entries) ==`);
process.exit(rejected === 0 && totalKeys > 0 ? 0 : 1);
