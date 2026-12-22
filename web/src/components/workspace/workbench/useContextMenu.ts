import { useEffect, useLayoutEffect, useRef, useState } from "react";

/**
 * State and placement of a `.wb-ctx-menu`: it closes on an outside press, Escape or scrolling, and
 * is kept inside the viewport.
 */
export function useContextMenu<T extends { x: number; y: number }>() {
  const [menu, setMenu] = useState<T | null>(null);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    const onScroll = (e: Event) => {
      // A long menu scrolls itself.
      if (!(e.target instanceof Node && ref.current?.contains(e.target))) close();
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [menu]);

  // Clamp the context menu to the real viewport bounds with comfortable edge breathing room.
  useLayoutEffect(() => {
    if (!menu || !ref.current) return;
    // Not getBoundingClientRect: the opening animation scales the menu down while it is measured.
    const { offsetWidth, offsetHeight } = ref.current;
    const edgeX = 12;
    const edgeY = 16;
    const maxX = Math.max(edgeX, window.innerWidth - offsetWidth - edgeX);
    const maxY = Math.max(edgeY, window.innerHeight - offsetHeight - edgeY);
    const x = Math.max(edgeX, Math.min(menu.x, maxX));
    const y = Math.max(edgeY, Math.min(menu.y, maxY));
    if (x !== menu.x || y !== menu.y) setMenu((prev) => (prev ? { ...prev, x, y } : prev));
  }, [menu]);

  return { menu, setMenu, ref };
}
