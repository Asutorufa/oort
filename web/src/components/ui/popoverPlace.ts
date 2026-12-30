/** Where a `Popover` goes. Kept apart from the component so that it can be tested without a DOM. */

export type Placement = "auto" | "top" | "bottom";
export type Align = "start" | "end" | "stretch";

export interface Pos {
  left: number;
  top?: number;
  bottom?: number;
  width?: number;
  minWidth: number;
  side: "top" | "bottom";
  maxHeight: number;
}

const GAP = 6;
/** Minimum distance from the viewport edges (borders and corners never touch the edge). */
export const MARGIN = 16;
/** A popover is never squeezed below this height; it covers its anchor instead. */
const MIN_HEIGHT = 160;

export function place(
  anchor: { left: number; right: number; top: number; bottom: number; width: number },
  content: { width: number; height: number },
  placement: Placement,
  align: Align,
  viewport: { width: number; height: number },
  /** How wide a wide anchor may make a layer that isn't stretched. */
  cap = Infinity,
): Pos {
  const below = viewport.height - anchor.bottom - GAP - MARGIN;
  const above = anchor.top - GAP - MARGIN;
  const side: "top" | "bottom" = placement === "top" ? "top" : placement === "bottom" ? "bottom" : below >= Math.min(content.height, 320) || below >= above ? "bottom" : "top";
  const width = align === "stretch" ? anchor.width : undefined;
  const minWidth = Math.min(anchor.width, cap);
  const w = width ?? Math.max(content.width, minWidth);
  let left = align === "end" ? anchor.right - w : anchor.left;
  // Stretched, it lines up with an anchor that is itself closer to the edge (the composer on a phone).
  const margin = align === "stretch" ? Math.max(0, Math.min(MARGIN, anchor.left)) : MARGIN;
  left = Math.max(margin, Math.min(left, viewport.width - w - margin));
  const maxHeight = Math.min(Math.max(MIN_HEIGHT, side === "bottom" ? below : above), viewport.height - MARGIN * 2);
  // Without that much room beside the anchor, slide over it rather than out of the viewport.
  const furthest = viewport.height - MARGIN - Math.min(content.height, maxHeight);
  return side === "bottom"
    ? { left, top: Math.min(anchor.bottom + GAP, furthest), width, minWidth, side, maxHeight }
    : { left, bottom: Math.min(viewport.height - anchor.top + GAP, furthest), width, minWidth, side, maxHeight };
}
