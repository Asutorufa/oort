import { MotionConfig } from "motion/react";
import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import type { ShareTheme } from "../../api/share";
import { blobToDataUrl, captureElement } from "../../lib/share/capture";
import type { WidgetBlock } from "../../lib/share/sources";
import { ThemeScope, token } from "../../theme/ThemeProvider";
import { asWidget, type WidgetActions } from "../../widgets/protocol";
import { Widget } from "../../widgets/WidgetRegistry";
import { WidgetShareContext } from "../../widgets/WidgetShare";

const nothing = async () => undefined;
const INERT: WidgetActions = { respond: nothing, prompt: nothing, compact: nothing, approve: nothing, deny: nothing };

export interface Stage {
  widgets: WidgetBlock[];
  theme: ShareTheme;
  /** Data URLs by call id. A widget that cannot be drawn is missing. */
  done: (pictures: Record<string, string>) => void;
}

const wait = (ms: number) => new Promise<void>((r) => window.setTimeout(r, ms));

/** Draws widgets out of sight and takes their pictures. */
export function WidgetStage({ widgets, theme, done }: Stage) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let gone = false;
    void (async () => {
      const out: Record<string, string> = {};
      await wait(400);
      // Charts are loaded when they are first needed, and draw their lines from left to right.
      for (let i = 0; i < 20 && box.current?.querySelector("[role=status]"); i++) await wait(150);
      if (box.current?.querySelector(".recharts-wrapper, .chart")) await wait(1700);
      for (const el of box.current?.querySelectorAll<HTMLElement>("[data-call]") ?? []) {
        if (gone) return;
        try {
          const { blob } = await captureElement(el, token("--bg-canvas", theme));
          out[el.dataset.call ?? ""] = await blobToDataUrl(blob);
        } catch {
          // Its title stands in for it.
        }
      }
      if (!gone) done(out);
    })();
    return () => {
      gone = true;
    };
  }, [widgets, theme, done]);

  return createPortal(
    <div className="share-stage" ref={box} aria-hidden="true" inert>
      <MotionConfig reducedMotion="always">
        <WidgetShareContext.Provider value={false}>
          <ThemeScope mode={theme}>
            {widgets.map((w) => {
              const spec = asWidget(w.spec);
              return (
                spec && (
                  <div key={w.call_id} data-call={w.call_id} className="share-stage-item">
                    <Widget id={`share-${w.call_id}`} spec={spec} laterUserTexts={[]} actions={INERT} disabled />
                  </div>
                )
              );
            })}
          </ThemeScope>
        </WidgetShareContext.Provider>
      </MotionConfig>
    </div>,
    document.body,
  );
}
