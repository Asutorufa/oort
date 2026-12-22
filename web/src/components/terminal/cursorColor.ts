/** WCAG relative luminance of a `#rrggbb` colour; `null` for any other notation. */
function luminance(color: string): number | null {
  const hex = /^#([0-9a-f]{6})$/i.exec(color.trim())?.[1];
  if (!hex) return null;
  const [r, g, b] = [0, 2, 4].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Non-text contrast (WCAG 1.4.11). */
const MIN_CONTRAST = 3;

/**
 * The accent as cursor colour, or `foreground` when it would not stand out: the viewport is dark
 * in light mode too, where some themes have a near-black accent.
 */
export function cursorColor(accent: string, background: string, foreground: string): string {
  const a = luminance(accent);
  const b = luminance(background);
  if (a === null || b === null) return foreground;
  const contrast = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  return contrast >= MIN_CONTRAST ? accent : foreground;
}
