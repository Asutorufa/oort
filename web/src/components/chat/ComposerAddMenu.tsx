import { useEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { CheckIcon, EditNoteIcon, PaperclipIcon, PlusIcon, StickerIcon } from "../../brand/Icons";
import type { SessionMode } from "../../api/types";
import type { Sticker } from "../../api/stickers";
import { useT } from "../../i18n";
import { StickerPicker } from "../stickers/StickerPicker";
import { Popover } from "../ui";

/** The composer's `+`: what can be added to the message, and Plan mode (#201). */
export function ComposerAddMenu({ button, disabled, stickersDisabled, onAttach, onSticker, mode, onToggleMode }: {
  button: RefObject<HTMLButtonElement | null>;
  disabled?: boolean;
  stickersDisabled?: boolean;
  onAttach: () => void;
  onSticker: (s: Sticker, sendNow: boolean) => void;
  mode: SessionMode;
  /** Unset where the chat has no Plan mode. */
  onToggleMode?: () => void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [stickers, setStickers] = useState(false);
  const menu = useRef<HTMLDivElement>(null);
  const items = () => [...(menu.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];

  useEffect(() => {
    if (open) requestAnimationFrame(() => items()[0]?.focus());
  }, [open]);

  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  const closeStickers = () => {
    setStickers(false);
    button.current?.focus();
  };
  const onKey = (e: KeyboardEvent) => {
    const all = items();
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1 }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      all[(to + all.length) % all.length]?.focus();
    } else if (e.key === "Tab") {
      e.preventDefault();
      close();
    }
  };

  return (
    <span className="add-anchor">
      <button
        ref={button}
        type="button"
        className={`tool-btn icon ${open || stickers ? "open" : ""}`}
        disabled={disabled}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={t("composer.add")}
        title={t("composer.add")}
        onClick={() => {
          setOpen(!open && !stickers);
          setStickers(false);
        }}
      >
        <PlusIcon size={16} />
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" className="add-pop">
        <div ref={menu} role="menu" aria-label={t("composer.add")} onKeyDown={onKey}>
          <button
            type="button"
            role="menuitem"
            className="add-row"
            onClick={() => {
              close();
              onAttach();
            }}
          >
            <PaperclipIcon size={16} />
            <span className="add-row-text">{t("composer.attachFile")}</span>
          </button>
          <button
            type="button"
            role="menuitem"
            className="add-row"
            disabled={stickersDisabled}
            onClick={() => {
              setOpen(false);
              setStickers(true);
            }}
          >
            <StickerIcon size={16} />
            <span className="add-row-text">{t("stickers.button")}</span>
          </button>
          {onToggleMode && (
            <div role="group" aria-label={t("composer.mode")}>
              <div className="tools-section">{t("composer.mode")}</div>
              <button
                type="button"
                role="menuitemcheckbox"
                aria-checked={mode === "plan"}
                className="add-row"
                onClick={() => {
                  close();
                  onToggleMode();
                }}
              >
                <EditNoteIcon size={16} />
                <span className="add-row-text">
                  {t("plan.plan")}
                  <small>{t("plan.planDesc")}</small>
                </span>
                {mode === "plan" ? <CheckIcon size={14} stroke={2} /> : <kbd className="pop-kbd">Shift+Tab</kbd>}
              </button>
            </div>
          )}
        </div>
      </Popover>
      <Popover anchor={button} open={stickers} onClose={closeStickers} placement="top" className="sticker-pop">
        <StickerPicker
          onPick={(s, sendNow) => {
            setStickers(false);
            onSticker(s, sendNow);
          }}
          onClose={closeStickers}
        />
      </Popover>
    </span>
  );
}
