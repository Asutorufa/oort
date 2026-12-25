/** Pictures are drawn at twice their size, for sharp text. */
export const PNG_SCALE = 2;
/** What every browser can still draw on one canvas: pixels along a side, and altogether. */
const MAX_SIDE = 16_000;
const MAX_AREA = 120_000_000;
/** The most pixels in a picture drawn in strips: programs have to open it as a whole. */
const MAX_PICTURE_AREA = 240_000_000;

/** The clipboard takes a picture unpacked; browsers crash on much larger ones. */
const MAX_COPY_AREA = 100_000_000;

export const fitsClipboard = (p: { width: number; height: number; scale: number }) => p.width * p.height * p.scale ** 2 <= MAX_COPY_AREA;

/** How much larger than itself a `width` × `height` page fits one canvas, up to [`PNG_SCALE`]. */
export function fitScale(width: number, height: number): number {
  if (!(width > 0) || !(height > 0)) return PNG_SCALE;
  return Math.min(PNG_SCALE, MAX_SIDE / width, MAX_SIDE / height, Math.sqrt(MAX_AREA / (width * height)));
}

/** The same for a picture drawn in strips, which only have to be narrow enough. */
export function stripScale(width: number, height: number): number {
  if (!(width > 0) || !(height > 0)) return PNG_SCALE;
  return Math.min(PNG_SCALE, MAX_SIDE / width, Math.sqrt(MAX_PICTURE_AREA / (width * height)));
}

/** Where a page is cut off. A conversation this long is still easy to read. */
export const maxHeight = (strips: boolean) => (strips ? 500_000 : MAX_SIDE * 2);
