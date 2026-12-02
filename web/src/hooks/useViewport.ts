import { useMediaQuery } from "./useQuoteSelection";
import { MEDIA_COARSE, MEDIA_PHONE, MEDIA_TABLET, type ViewportTier } from "../lib/viewport";

export {
  PHONE_MAX_WIDTH,
  TABLET_MAX_WIDTH,
  SPLIT_MIN_PANE_PX,
  viewportTier,
  clampCanvasWidthPct,
  availableCanvasPresets,
  type ViewportTier,
} from "../lib/viewport";

/**
 * Returns the current responsive tier (`phone` / `tablet` / `desktop`) and whether the primary
 * pointer is coarse (touchscreen).
 */
export function useViewport() {
  const isPhone = useMediaQuery(MEDIA_PHONE);
  const isTablet = useMediaQuery(MEDIA_TABLET);
  const isCoarse = useMediaQuery(MEDIA_COARSE);
  const tier: ViewportTier = isPhone ? "phone" : isTablet ? "tablet" : "desktop";
  return {
    tier,
    isPhone,
    isTablet,
    isDesktop: tier === "desktop",
    isCoarse,
  };
}
