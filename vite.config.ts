import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Tauri v2 + Vite. The Rust side runs `npm run dev` (this server) for `tauri dev`
// and `npm run build` (vite build -> dist) for `tauri build`.
export default defineConfig({
  plugins: [react()],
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
