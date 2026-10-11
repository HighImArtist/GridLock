/// <reference types="node" />
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import pkg from './package.json' with { type: 'json' };

// Tauri v2 + Vite. The Rust side runs `npm run dev` (this server) for `tauri dev`
// and `npm run build` (vite build -> dist) for `tauri build`.
export default defineConfig({
  // The real folder, not a junction/symlink to it: when the project is opened
  // through a link (E:\GridLock → E:\Personal\Software\GridLock) Vite would
  // take the root from the link but resolve index.html to the real path, and
  // the build fails with a "../…/index.html" asset name.
  root: realpathSync.native(fileURLToPath(new URL('.', import.meta.url))),
  plugins: [react()],
  // One version source: package.json (kept in lockstep with tauri.conf.json and
  // Cargo.toml) — the sidebar, titlebar and startup audit line all read this.
  define: { __APP_VERSION__: JSON.stringify(pkg.version) },
  // Tauri expects a fixed, predictable dev server.
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
  },
  build: {
    // WebView2 is evergreen Chromium — target modern output.
    target: 'esnext',
    outDir: 'dist',
    emptyOutDir: true,
  },
});
