/** Consolidated layout breakpoints and split-pane math (see issue #91). */
export const PHONE_MAX_WIDTH = 767;
export const TABLET_MAX_WIDTH = 1100;
export const SPLIT_MIN_PANE_PX = 300;

export type ViewportTier = "phone" | "tablet" | "desktop";

export const MEDIA_PHONE = `(max-width: ${PHONE_MAX_WIDTH}px)`;
export const MEDIA_TABLET = `(min-width: ${PHONE_MAX_WIDTH + 1}px) and (max-width: ${TABLET_MAX_WIDTH}px)`;
export const MEDIA_COARSE = "(pointer: coarse)";

/** Classifies a viewport width into one of the three layout tiers. */
export function viewportTier(width: number): ViewportTier {
  if (width <= PHONE_MAX_WIDTH) return "phone";
  if (width <= TABLET_MAX_WIDTH) return "tablet";
  return "desktop";
}

/**
 * Clamps the split Canvas width percentage so neither Chat nor Canvas shrinks below `minPanePx`
 * when the container is wide enough to hold both, while still respecting the `[30%, 72%]` bounds.
 */
export function clampCanvasWidthPct(
  containerWidth: number,
  desiredPct: number,
  minPanePx = SPLIT_MIN_PANE_PX,
): number {
  const rounded = Math.round(desiredPct * 10) / 10;
  if (!Number.isFinite(containerWidth) || containerWidth <= 0) {
    return Math.max(30, Math.min(72, rounded));
  }
  const minPct = Math.max(30, Math.min(50, (minPanePx / containerWidth) * 100));
  const maxPct = Math.min(72, Math.max(50, ((containerWidth - minPanePx) / containerWidth) * 100));
  const lo = Math.min(minPct, maxPct);
  const hi = Math.max(minPct, maxPct);
  return Math.round(Math.max(lo, Math.min(hi, rounded)) * 10) / 10;
}

/**
 * Returns which Canvas viewport presets (`tablet` = 768px, `mobile` = 390px) are meaningful
 * for the current tier and pane width.
 */
export function availableCanvasPresets(tier: ViewportTier, paneWidthPx: number | null): {
  showPresets: boolean;
  showTabletPreset: boolean;
  showMobilePreset: boolean;
} {
  if (tier === "phone") {
    return { showPresets: false, showTabletPreset: false, showMobilePreset: false };
  }
  if (tier === "tablet") {
    const w = paneWidthPx ?? 768;
    const showTabletPreset = w >= 768;
    const showMobilePreset = w >= 390;
    return {
      showPresets: showTabletPreset || showMobilePreset,
      showTabletPreset,
      showMobilePreset,
    };
  }
  return { showPresets: true, showTabletPreset: true, showMobilePreset: true };
}
