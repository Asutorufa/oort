import { AnimatePresence, motion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { grow, popover } from "../../lib/motion";
import { useScopeLook } from "../../theme/ThemeProvider";
import { MARGIN, place, type Align, type Placement, type Pos } from "./popoverPlace";

export type { Placement };

/** The `cap` of a menu of names. */
export const MENU_CAP = 420;

/** Dispatched on `window` to dismiss every open popover (e.g. when a full-screen layer opens). */
export const CLOSE_POPOVERS = "oort:close-popovers";

/** The open popovers, the last one on top: Esc closes only the topmost that is in sight. */
const layers: RefObject<HTMLElement | null>[] = [];
const inSight = (anchor: RefObject<HTMLElement | null>) => (anchor.current?.getClientRects().length ?? 0) > 0;

/**
 * A floating layer anchored to an element: rendered in a portal, flips to the side with room
 * (or the side asked for), follows its anchor, closes on outside click and Esc. While the anchor's
 * view is hidden the layer is out of sight too; once the view is covered (inert) it closes.
 */
export function Popover({
  anchor,
  open,
  onClose,
  placement = "auto",
  align = "start",
  className = "",
  children,
  role,
  labelledBy,
  keepOnOutsideClick = false,
  cap,
}: {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  onClose: () => void;
  placement?: Placement;
  align?: Align;
  className?: string;
  children: ReactNode;
  role?: string;
  labelledBy?: string;
  /** For a form, whose input a stray click must not throw away. */
  keepOnOutsideClick?: boolean;
  /** A list of names: never wider than this, or their check marks end up far away. */
  cap?: number;
}) {
  const look = useScopeLook();
  const box = useRef<HTMLDivElement>(null);
  /** The last press inside the React tree, which includes layers this popover's content portals out. */
  const pressed = useRef<Event | null>(null);
  const [pos, setPos] = useState<Pos | null>(null);
  /** The middle of the anchor, from the left edge of the layer: it grows out of there. */
  const [origin, setOrigin] = useState(0);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const update = useCallback(() => {
    const el = anchor.current;
    if (!el) return;
    if (el.closest("[inert]")) return onCloseRef.current();
    if (el.getClientRects().length === 0) return setPos(null);
    const a = el.getBoundingClientRect();
    const content = { width: box.current?.offsetWidth ?? a.width, height: box.current?.scrollHeight ?? 240 };
    const next = place(a, content, placement, align, { width: document.documentElement.clientWidth || window.innerWidth, height: window.innerHeight }, cap);
    setOrigin(Math.round(a.left + a.width / 2 - next.left));
    // Skip no-op updates (scroll/resize fire often; equal positions must not re-render).
    setPos((cur) => (cur && (Object.keys(next) as (keyof Pos)[]).every((k) => cur[k] === next[k]) ? cur : next));
  }, [anchor, placement, align, cap]);

  useLayoutEffect(() => {
    if (!open) return;
    update();
    // Second pass once the content has a size.
    const raf = requestAnimationFrame(update);
    return () => cancelAnimationFrame(raf);
  }, [open, update]);

  // The anchor grows (a composer being typed in), moves with its container, or is hidden with its view.
  useEffect(() => {
    const el = anchor.current;
    if (!open || !el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(update);
    ro.observe(el);
    if (el.offsetParent) ro.observe(el.offsetParent);
    // Its own width: a wider page can need another place on a narrow screen.
    let width = box.current?.offsetWidth;
    const own = new ResizeObserver(() => {
      if (box.current?.offsetWidth === width) return;
      width = box.current?.offsetWidth;
      update();
    });
    if (box.current) own.observe(box.current);
    return () => {
      ro.disconnect();
      own.disconnect();
    };
  }, [open, anchor, update]);

  useEffect(() => {
    if (!open) return;
    layers.push(anchor);
    return () => void layers.splice(layers.lastIndexOf(anchor), 1);
  }, [open, anchor]);

  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => {
      if (keepOnOutsideClick || pressed.current === e) return;
      const t = e.target as Node;
      if (!box.current?.contains(t) && !anchor.current?.contains(t)) onCloseRef.current();
    };
    let blurTimer: number | undefined;
    const onBlur = () => {
      if (keepOnOutsideClick) return;
      window.clearTimeout(blurTimer);
      // Clicking into an iframe blurs the parent window; some browsers update activeElement on the next tick.
      blurTimer = window.setTimeout(() => {
        const active = document.activeElement;
        if (active instanceof HTMLIFrameElement && !box.current?.contains(active)) onCloseRef.current();
      }, 0);
    };
    const onMessage = (e: MessageEvent) => {
      if (keepOnOutsideClick) return;
      const d = e.data as { type?: unknown } | null;
      if (!d || typeof d !== "object" || d.type !== "oort:canvas:interact") return;
      if (box.current) {
        for (const frame of box.current.querySelectorAll("iframe")) {
          if (frame.contentWindow === e.source) return;
        }
      }
      onCloseRef.current();
    };
    const onCloseAll = () => onCloseRef.current();
    const esc = (e: KeyboardEvent) => {
      // Esc during IME composition only cancels the composition.
      if (e.key !== "Escape" || e.isComposing) return;
      // Esc belongs to a folder browser or a large image on top of the popover, not to the popover under it.
      if (document.querySelector("body > .wsp-backdrop, body > .lightbox")) return;
      if (layers.filter(inSight).at(-1) !== anchor) return;
      // Not to the popover under this one either, which is the topmost from here on.
      e.stopImmediatePropagation();
      onCloseRef.current();
    };
    window.addEventListener("pointerdown", outside);
    window.addEventListener("blur", onBlur);
    window.addEventListener("message", onMessage);
    window.addEventListener(CLOSE_POPOVERS, onCloseAll);
    window.addEventListener("keydown", esc, true);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => {
      window.clearTimeout(blurTimer);
      window.removeEventListener("pointerdown", outside);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("message", onMessage);
      window.removeEventListener(CLOSE_POPOVERS, onCloseAll);
      window.removeEventListener("keydown", esc, true);
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
    };
  }, [open, anchor, update, keepOnOutsideClick]);

  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div
          ref={box}
          role={role}
          aria-labelledby={labelledBy}
          className={`pop ${className}`}
          {...look}
          onPointerDownCapture={(e) => (pressed.current = e.nativeEvent)}
          variants={align === "stretch" ? popover((pos?.side ?? placement) === "top" ? "bottom" : "top") : grow}
          initial="hidden"
          animate="shown"
          exit="exit"
          style={{
            position: "fixed",
            left: pos?.left ?? -9999,
            top: pos?.top,
            bottom: pos?.bottom,
            width: pos?.width,
            minWidth: pos?.minWidth,
            maxHeight: pos?.maxHeight,
            maxWidth: `min(calc(100vw - ${MARGIN * 2}px), ${cap ? `${cap}px` : "100vw"})`,
            transformOrigin: `${origin}px ${pos?.side === "top" ? "100%" : "0%"}`,
          }}
        >
          {children}
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}
