import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import pkg from './package.json' with { type: 'json' };

// Tauri v2 + Vite. The Rust side runs `npm run dev` (this server) for `tauri dev`
// and `npm run build` (vite build -> dist) for `tauri build`.
export default defineConfig({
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
