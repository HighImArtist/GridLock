// Country list + flag helpers for the VPN location picker. Windows' Segoe UI
// Emoji omits flag glyphs, so the UI renders flags with the bundled "Twemoji
// Country Flags" font via the `.flag` class (see src/styles/flags.css).

export interface Country { code: string; name: string }

// ISO 3166-1 alpha-2. Not exhaustive — covers the locations mainstream WireGuard
// providers (Mullvad, Proton, IVPN, AzireVPN, self-hosted peers…) commonly offer.
export const COUNTRIES: Country[] = [
  { code: 'AL', name: 'Albania' },
  { code: 'AU', name: 'Australia' },
  { code: 'AT', name: 'Austria' },
  { code: 'BE', name: 'Belgium' },
  { code: 'BR', name: 'Brazil' },
  { code: 'BG', name: 'Bulgaria' },
  { code: 'CA', name: 'Canada' },
  { code: 'CL', name: 'Chile' },
  { code: 'CO', name: 'Colombia' },
  { code: 'HR', name: 'Croatia' },
  { code: 'CY', name: 'Cyprus' },
  { code: 'CZ', name: 'Czechia' },
  { code: 'DK', name: 'Denmark' },
  { code: 'EE', name: 'Estonia' },
  { code: 'FI', name: 'Finland' },
  { code: 'FR', name: 'France' },
  { code: 'DE', name: 'Germany' },
  { code: 'GR', name: 'Greece' },
  { code: 'HK', name: 'Hong Kong' },
  { code: 'HU', name: 'Hungary' },
  { code: 'IS', name: 'Iceland' },
  { code: 'IN', name: 'India' },
  { code: 'ID', name: 'Indonesia' },
  { code: 'IE', name: 'Ireland' },
  { code: 'IL', name: 'Israel' },
  { code: 'IT', name: 'Italy' },
  { code: 'JP', name: 'Japan' },
  { code: 'LV', name: 'Latvia' },
  { code: 'LT', name: 'Lithuania' },
  { code: 'LU', name: 'Luxembourg' },
  { code: 'MY', name: 'Malaysia' },
  { code: 'MX', name: 'Mexico' },
  { code: 'MD', name: 'Moldova' },
  { code: 'NL', name: 'Netherlands' },
  { code: 'NZ', name: 'New Zealand' },
  { code: 'NO', name: 'Norway' },
  { code: 'PL', name: 'Poland' },
  { code: 'PT', name: 'Portugal' },
  { code: 'RO', name: 'Romania' },
  { code: 'RS', name: 'Serbia' },
  { code: 'SG', name: 'Singapore' },
  { code: 'SK', name: 'Slovakia' },
  { code: 'SI', name: 'Slovenia' },
  { code: 'ZA', name: 'South Africa' },
  { code: 'KR', name: 'South Korea' },
  { code: 'ES', name: 'Spain' },
  { code: 'SE', name: 'Sweden' },
  { code: 'CH', name: 'Switzerland' },
  { code: 'TW', name: 'Taiwan' },
  { code: 'TH', name: 'Thailand' },
  { code: 'TR', name: 'Türkiye' },
  { code: 'UA', name: 'Ukraine' },
  { code: 'AE', name: 'United Arab Emirates' },
  { code: 'GB', name: 'United Kingdom' },
  { code: 'US', name: 'United States' },
];

const NAME_BY_CODE: Record<string, string> = Object.fromEntries(COUNTRIES.map((c) => [c.code, c.name]));

/** ISO2 code → regional-indicator flag emoji (e.g. 'NL' → 🇳🇱). '' if invalid. */
export function flagEmoji(code: string | undefined): string {
  if (!code) return '';
  const cc = code.toUpperCase();
  if (!/^[A-Z]{2}$/.test(cc)) return '';
  return String.fromCodePoint(...[...cc].map((ch) => 0x1f1e6 + ch.charCodeAt(0) - 65));
}

/** ISO2 code → display name (falls back to the upper-cased code). */
export function countryName(code: string | undefined): string {
  if (!code) return '';
  return NAME_BY_CODE[code.toUpperCase()] || code.toUpperCase();
}

/**
 * Best-effort: pull an ISO2 code from a free-text label like "Netherlands 🇳🇱"
 * or "Amsterdam, NL" — used for configs imported before the country picker, so
 * they still get a flag.
 */
export function deriveCountryCode(label: string | undefined): string {
  if (!label) return '';
  // 1) An embedded flag emoji (two regional indicators) decodes straight to a code.
  const ri = [...label].map((ch) => ch.codePointAt(0) ?? 0).filter((cp) => cp >= 0x1f1e6 && cp <= 0x1f1ff);
  if (ri.length >= 2) {
    const code = String.fromCharCode(ri[0] - 0x1f1e6 + 65, ri[1] - 0x1f1e6 + 65);
    if (NAME_BY_CODE[code]) return code;
  }
  // 2) A country name substring.
  const lower = label.toLowerCase();
  const byName = COUNTRIES.find((c) => lower.includes(c.name.toLowerCase()));
  if (byName) return byName.code;
  // 3) A standalone 2-letter code token.
  const m = /\b([A-Za-z]{2})\b/.exec(label);
  if (m) { const code = m[1].toUpperCase(); if (NAME_BY_CODE[code]) return code; }
  return '';
}
