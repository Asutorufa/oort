import { AnimatePresence } from "motion/react";
import { lazy, Suspense, useEffect, useState } from "react";
import { useT } from "../../i18n";
import { onOpenShare, type ShareTarget } from "./events";

const ShareDialogs = lazy(() => import("./ShareDialogs"));

/** Pages that list what a share file can hold: a file dropped anywhere on them is imported. */
const DROP_PAGES = /^#\/(bots|presets|skills)\b/;
const isShareFile = (f: File) => /\.(json|png)$/i.test(f.name);

/** Mounted once: opens the share dialogs, which are loaded when they are first needed. */
export function ShareHost() {
  const t = useT();
  const [target, setTarget] = useState<ShareTarget | null>(null);
  const [opened, setOpened] = useState(0);
  const [over, setOver] = useState(false);
  useEffect(
    () =>
      onOpenShare((x) => {
        setTarget(x);
        setOpened((n) => n + 1);
      }),
    [],
  );

  useEffect(() => {
    const mine = (e: DragEvent) => DROP_PAGES.test(window.location.hash) && !!e.dataTransfer?.types.includes("Files") && !document.querySelector(".modal-backdrop");
    const onOver = (e: DragEvent) => {
      if (!mine(e)) return;
      e.preventDefault();
      setOver(true);
    };
    const onLeave = (e: DragEvent) => {
      if (!e.relatedTarget) setOver(false);
    };
    const onDrop = (e: DragEvent) => {
      setOver(false);
      if (e.defaultPrevented || !mine(e)) return;
      e.preventDefault();
      const file = [...(e.dataTransfer?.files ?? [])].find(isShareFile);
      if (file) {
        setTarget({ type: "import", file });
        setOpened((n) => n + 1);
      }
    };
    window.addEventListener("dragover", onOver);
    window.addEventListener("dragleave", onLeave);
    window.addEventListener("drop", onDrop);
    return () => {
      window.removeEventListener("dragover", onOver);
      window.removeEventListener("dragleave", onLeave);
      window.removeEventListener("drop", onDrop);
    };
  }, []);

  return (
    <>
      {over && <div className="share-drop-page">{t("share.import.dropHere")}</div>}
      <Suspense fallback={null}>
        {/* The class tells App that Esc is for the dialog, not for the settings below it. */}
        <div className="share-host">
          <AnimatePresence>{target && <ShareDialogs key={opened} target={target} onClose={() => setTarget(null)} />}</AnimatePresence>
        </div>
      </Suspense>
    </>
  );
}
