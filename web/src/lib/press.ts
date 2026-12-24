/** Where the reader last pressed, so that what the press opens can come from there. */

/** Later than this, whatever opens did not come from the press. */
const FRESH = 1200;

let last: { x: number; y: number; at: number } | null = null;

if (typeof window !== "undefined") {
  window.addEventListener("pointerdown", (e) => (last = { x: e.clientX, y: e.clientY, at: performance.now() }), true);
  // Opened with the keyboard, a dialog comes from its own middle.
  window.addEventListener("keydown", () => (last = null), true);
}

/**
 * The `ref` of a dialog that scales in (`grow`, `dialog`): it grows out of the press, and goes back
 * there. With a ref of its own, call it in a layout effect: after the first paint it would jump.
 */
export function fromPress(el: HTMLElement | null) {
  if (!el || !last || performance.now() - last.at > FRESH) return;
  // The middle of the box stays where it is however far it is scaled, unlike its corners.
  const r = el.getBoundingClientRect();
  const left = r.left + r.width / 2 - el.offsetWidth / 2;
  const top = r.top + r.height / 2 - el.offsetHeight / 2;
  el.style.transformOrigin = `${Math.round(last.x - left)}px ${Math.round(last.y - top)}px`;
}
