/**
 * Hover tooltips for icon-only controls, everywhere in the app.
 *
 * Buttons that show only an icon (or whose label a narrow layout has hidden) carry their name in
 * `title` or `aria-label`. The browser's own `title` bubble is slow, unstyled and, in some
 * webviews, never shown, so one delegated listener shows a styled tip for them instead. While
 * the tip is up the `title` attribute is parked in `data-tip-title`, so both never show at once.
 *
 * A control that has visible text keeps the native `title` (it is extra detail, not its name).
 * Opt in with `data-tip` (any element, visible text or not); opt out with `data-no-tip`.
 */

export type Rect = { left: number; top: number; right: number; bottom: number; width: number; height: number };
export type Size = { width: number; height: number };

const GAP = 6;
const MARGIN = 6;
const DELAY_MS = 350;
/** After one tip closed, the next one opens at once while moving along a toolbar. */
const WARM_MS = 400;

const CONTROL = "button, a[href], summary, [role=button], [role=tab], [role=link], [role=menuitem], [role=switch], [role=checkbox], .select-trigger";
const NAMED = "[title], [data-tip-title], [aria-label]";

/** Where the tip goes: above the anchor, else below; centred and kept inside the viewport. */
export function placeTip(anchor: Rect, tip: Size, viewport: Size): { left: number; top: number; side: "top" | "bottom" } {
  const above = anchor.top - GAP - tip.height;
  const side = above >= MARGIN || anchor.bottom + GAP + tip.height > viewport.height - MARGIN ? "top" : "bottom";
  const top = side === "top" ? Math.max(MARGIN, above) : anchor.bottom + GAP;
  const centred = anchor.left + anchor.width / 2 - tip.width / 2;
  const left = Math.min(Math.max(MARGIN, centred), Math.max(MARGIN, viewport.width - MARGIN - tip.width));
  return { left: Math.round(left), top: Math.round(top), side };
}

/** The tip's text: the control's `title`, else its `aria-label`; blank and whitespace count as none. */
export function tipLabel(title: string | null, ariaLabel: string | null): string | null {
  const text = (title ?? "").trim() || (ariaLabel ?? "").trim();
  return text || null;
}

function anchorOf(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof Element)) return null;
  // A plain `title` on a non-control (a truncated name, a badge) stays the browser's, unless it opts in.
  const el = target.closest<HTMLElement>(`${CONTROL}, [data-tip]`);
  if (!el || !el.matches(NAMED) || el.closest("[data-no-tip]")) return null;
  if (el.getAttribute("aria-expanded") === "true") return null;
  if (el.hasAttribute("data-tip")) return el;
  // Icon-only: nothing readable is drawn (hidden labels do not count in innerText).
  if ((el.innerText ?? "").trim() !== "") return null;
  return el;
}

export function installHoverTips(doc: Document = document): () => void {
  const tip = doc.createElement("div");
  tip.className = "hover-tip";
  tip.setAttribute("role", "tooltip");
  tip.id = "oort-hover-tip";
  let anchor: HTMLElement | null = null;
  let timer: number | undefined;
  let lastHidden = 0;

  const restoreTitle = (el: HTMLElement) => {
    const parked = el.getAttribute("data-tip-title");
    if (parked === null) return;
    el.removeAttribute("data-tip-title");
    // React may have set a new title meanwhile; that one wins.
    if (!el.hasAttribute("title")) el.setAttribute("title", parked);
  };

  const hide = () => {
    window.clearTimeout(timer);
    timer = undefined;
    if (!anchor) return;
    restoreTitle(anchor);
    if (anchor.getAttribute("aria-describedby") === tip.id) anchor.removeAttribute("aria-describedby");
    anchor = null;
    if (tip.isConnected) {
      tip.remove();
      lastHidden = performance.now();
    }
  };

  const show = (el: HTMLElement) => {
    if (!el.isConnected) return hide();
    const text = tipLabel(el.getAttribute("title") ?? el.getAttribute("data-tip-title"), el.getAttribute("aria-label"));
    if (!text) return hide();
    tip.textContent = text;
    if (!tip.isConnected) doc.body.append(tip);
    const pos = placeTip(el.getBoundingClientRect(), { width: tip.offsetWidth, height: tip.offsetHeight }, { width: window.innerWidth, height: window.innerHeight });
    tip.style.left = `${pos.left}px`;
    tip.style.top = `${pos.top}px`;
    tip.dataset.side = pos.side;
    if (!el.hasAttribute("aria-describedby")) el.setAttribute("aria-describedby", tip.id);
  };

  const arm = (el: HTMLElement) => {
    if (anchor === el) return;
    hide();
    anchor = el;
    const title = el.getAttribute("title");
    if (title !== null) {
      el.setAttribute("data-tip-title", title);
      el.removeAttribute("title");
    }
    const warm = performance.now() - lastHidden < WARM_MS;
    timer = window.setTimeout(() => show(el), warm ? 0 : DELAY_MS);
  };

  const onOver = (e: PointerEvent) => {
    if (e.pointerType === "touch") return;
    const el = anchorOf(e.target);
    if (el) arm(el);
    else if (anchor && !(e.target instanceof Node && anchor.contains(e.target))) hide();
  };
  const onOut = (e: PointerEvent) => {
    if (!anchor) return;
    const to = e.relatedTarget;
    if (to instanceof Node && anchor.contains(to)) return;
    hide();
  };
  const onFocus = (e: FocusEvent) => {
    const el = anchorOf(e.target);
    if (el && el.matches(":focus-visible")) arm(el);
  };
  const onFocusOut = (e: FocusEvent) => {
    if (anchor && e.target === anchor) hide();
  };

  const opts = { capture: true, passive: true } as const;
  doc.addEventListener("pointerover", onOver, opts);
  doc.addEventListener("pointerout", onOut, opts);
  doc.addEventListener("pointerdown", hide, opts);
  doc.addEventListener("keydown", hide, opts);
  doc.addEventListener("focusin", onFocus, opts);
  doc.addEventListener("focusout", onFocusOut, opts);
  doc.addEventListener("scroll", hide, opts);
  window.addEventListener("blur", hide);
  window.addEventListener("resize", hide);
  return () => {
    hide();
    doc.removeEventListener("pointerover", onOver, opts);
    doc.removeEventListener("pointerout", onOut, opts);
    doc.removeEventListener("pointerdown", hide, opts);
    doc.removeEventListener("keydown", hide, opts);
    doc.removeEventListener("focusin", onFocus, opts);
    doc.removeEventListener("focusout", onFocusOut, opts);
    doc.removeEventListener("scroll", hide, opts);
    window.removeEventListener("blur", hide);
    window.removeEventListener("resize", hide);
  };
}
