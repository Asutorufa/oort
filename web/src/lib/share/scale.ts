/** Pictures are drawn at twice their size, for sharp text. */
export const PNG_SCALE = 2;
/** What every browser can still draw on one canvas: pixels along a side, and altogether. */
const MAX_SIDE = 16_000;
const MAX_AREA = 120_000_000;
/** Taller pages are cut off; at this height they are already drawn at half their size. */
export const MAX_HEIGHT = MAX_SIDE * 2;

/** How much larger than itself a `width` × `height` page can be drawn, up to [`PNG_SCALE`]. */
export function fitScale(width: number, height: number, wanted = PNG_SCALE): number {
  if (!(width > 0) || !(height > 0)) return wanted;
  return Math.min(wanted, MAX_SIDE / width, MAX_SIDE / height, Math.sqrt(MAX_AREA / (width * height)));
}
