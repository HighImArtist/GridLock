/** @type {import('tailwindcss').Config} */
export default {
  // Point at the shell + every TS component so utility classes are tree-shaken correctly.
  content: ['./index.html', './src/**/*.{ts,js,html}'],
  theme: {
    extend: {
      colors: {
        // Cybernetic palette — high-contrast crimson over deep grays / near-black.
        crimson: {
          DEFAULT: '#ff2740',
          400: '#ff5063',
          600: '#e11d2e',
          700: '#b3121f',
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
      boxShadow: {
        glow: '0 0 22px -4px rgba(255,39,64,0.45)',
      },
    },
  },
  plugins: [],
};
