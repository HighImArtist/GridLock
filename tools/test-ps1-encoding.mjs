// Windows PowerShell 5.1 reads a .ps1 WITHOUT a byte-order mark in the ANSI code
// page, so any non-ASCII character (an em dash, an ellipsis) in a BOM-less script
// is mis-decoded, and a "—" becomes a closing quote that breaks the parse
// ("Missing closing '}'"). Every script must be ASCII-only or carry a UTF-8 BOM.
//
//   node tools/test-ps1-encoding.mjs   (exit 1 on failure)
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const walk = (d) => readdirSync(d, { withFileTypes: true }).flatMap((e) =>
  e.name === 'node_modules' || e.name === 'target' || e.name.startsWith('.') ? []
    : e.isDirectory() ? walk(path.join(d, e.name)) : e.name.endsWith('.ps1') ? [path.join(d, e.name)] : []);

let bad = 0;
for (const f of walk(repo)) {
  const b = readFileSync(f);
  const bom = b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf;
  const nonAscii = b.findIndex((x, i) => x > 0x7f && !(bom && i < 3));
  const rel = path.relative(repo, f);
  if (!bom && nonAscii >= 0) {
    const line = b.subarray(0, nonAscii).toString('latin1').split('\n').length;
    console.log(`FAIL ${rel}: non-ASCII at line ${line} without a UTF-8 BOM`);
    bad++;
  } else {
    console.log(`ok   ${rel}${bom ? ' (UTF-8 BOM)' : ' (ASCII)'}`);
  }
}
process.exit(bad ? 1 : 0);
