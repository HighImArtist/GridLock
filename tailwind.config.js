/** @type {import('tailwindcss').Config} */
export default {
  // Point at the shell + every TS/TSX component so utility classes are tree-shaken correctly.
  content: ['./index.html', './src/**/*.{ts,tsx,js,jsx,html}'],
  theme: {
    extend: {
      colors: {
        // GridLock v3 palette — vibrant electric blue over deep obsidian grays.
        // `accent` reads the live CSS var so theme stays single-sourced in legacy.css.
        accent: {
          DEFAULT: 'var(--accent)',
          light: 'var(--accent2)',
          dark: 'var(--accent3)',
        },
        electric: {
          DEFAULT: '#3498db',
          400: '#5dade2',
          600: '#2980b9',
          700: '#1f6391',
        },
        ink: {
          950: '#0a0a0f',
          900: '#111118',
          800: '#16161e',
          700: '#1c1c26',
          600: '#22222e',
        },
      },
      fontFamily: {
        sans: ['Mona Sans', 'ui-sans-serif', 'system-ui', 'sans-serif'],
        mono: ['Geist Mono', 'ui-monospace', 'monospace'],
      },
      borderRadius: {
        card: '12px',
      },
      boxShadow: {
        glow: '0 0 22px -4px rgba(52,152,219,0.45)',
      },
    },
  },
  plugins: [],
};
