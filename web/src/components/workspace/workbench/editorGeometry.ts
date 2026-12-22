/** Measures places in the `<textarea>` overlay of `CodeEditor`. */

export interface TextMetrics {
  lineHeight: number;
  padTop: number;
  padLeft: number;
  padRight: number;
  font: string;
}

export function textMetrics(ta: HTMLElement): TextMetrics {
  const cs = window.getComputedStyle(ta);
  return {
    lineHeight: Number.parseFloat(cs.lineHeight) || 20,
    padTop: Number.parseFloat(cs.paddingTop) || 12,
    padLeft: Number.parseFloat(cs.paddingLeft) || 14,
    padRight: Number.parseFloat(cs.paddingRight) || 14,
    font: cs.font || `${cs.fontSize} ${cs.fontFamily}`,
  };
}

let measureCtx: CanvasRenderingContext2D | null = null;

export function measureTextWidth(text: string, font: string): number {
  measureCtx ??= document.createElement("canvas").getContext("2d");
  if (!measureCtx) return text.length * 7.5;
  measureCtx.font = font;
  // Match CSS `tab-size: 2` on `.wb-code-pre` / `.wb-code-ta`.
  return measureCtx.measureText(text.replaceAll("\t", "  ")).width;
}

/** 0-based index of the character at `relX` pixels in `lineText`; its length when past the end. */
export function columnAtX(lineText: string, relX: number, font: string): number {
  const chW = Math.max(4, measureTextWidth("M", font));
  let guess = Math.max(0, Math.min(lineText.length - 1, Math.floor(relX / chW)));
  while (guess > 0 && measureTextWidth(lineText.slice(0, guess), font) > relX) guess -= 1;
  while (guess < lineText.length && measureTextWidth(lineText.slice(0, guess + 1), font) <= relX) guess += 1;
  return guess;
}

/**
 * Places a popover below lines `[top, bottom]` (pixels in a wrapper of the given size), or above
 * them when there is more room there.
 */
export function popoverStyle(
  wrap: { width: number; height: number },
  lines: { top: number; bottom: number },
  anchorX: number,
  size: { width: number; height: number },
): { left: number; top?: number; bottom?: number; maxHeight: number } {
  const edge = 8;
  const left = Math.max(12, Math.min(wrap.width - size.width - 12, anchorX));
  const below = wrap.height - lines.bottom - edge;
  const above = lines.top - edge;
  return below >= size.height || below >= above
    ? { left, top: Math.max(edge, Math.min(lines.bottom + 4, wrap.height - 80)), maxHeight: Math.max(72, Math.min(size.height, below - 4)) }
    : { left, bottom: wrap.height - Math.min(lines.top, wrap.height) + 4, maxHeight: Math.min(size.height, above - 4) };
}
