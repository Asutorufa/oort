// A list of short ids as removable chips, added from suggestions or typed freely (Enter or a
// comma). Without suggestions it is a plain free-entry field.
import { AnimatePresence, motion } from "motion/react";
import { useRef, useState } from "react";
import { XIcon } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { Popover } from "../../components/ui/Popover";
import { fade } from "../../lib/motion";
import { splitEntries, type Suggestion } from "./openrouter";

export function ChipInput({
  values,
  onChange,
  suggest,
  placeholder,
  ariaLabel,
  disabled,
  mono = true,
}: {
  values: string[];
  onChange: (v: string[]) => void;
  /** Candidates for the typed text, already without `values`. */
  suggest?: (query: string) => Suggestion[];
  placeholder?: string;
  ariaLabel?: string;
  disabled?: boolean;
  mono?: boolean;
}) {
  const { t } = useI18n();
  const [text, setText] = useState("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const wrap = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const shown = suggest ? suggest(text).slice(0, 40) : [];

  const add = (entries: string[]) => {
    const next = [...values];
    for (const e of entries) if (!next.some((v) => v.toLowerCase() === e.toLowerCase())) next.push(e);
    if (next.length !== values.length) onChange(next);
    setText("");
    setActive(0);
  };
  const remove = (v: string) => onChange(values.filter((x) => x !== v));

  return (
    <div ref={wrap} className={`token-field ${disabled ? "disabled" : ""}`} onClick={() => input.current?.focus()}>
      <AnimatePresence initial={false}>
        {values.map((v) => (
          <motion.span key={v} className={`token ${mono ? "mono" : ""}`} layout initial={{ opacity: 0, scale: 0.9 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: 0.9 }} transition={fade}>
            <span className="token-text">{v}</span>
            {!disabled && (
              <button type="button" className="token-x" aria-label={t("provx.removeChip", { value: v })} onClick={(e) => (e.stopPropagation(), remove(v))}>
                <XIcon size={10} />
              </button>
            )}
          </motion.span>
        ))}
      </AnimatePresence>
      <input
        ref={input}
        value={text}
        disabled={disabled}
        aria-label={ariaLabel}
        placeholder={values.length ? "" : placeholder}
        role={suggest ? "combobox" : undefined}
        aria-expanded={suggest ? open : undefined}
        onFocus={() => setOpen(true)}
        onBlur={() => {
          setOpen(false);
          if (text.trim()) add(splitEntries(text));
        }}
        onChange={(e) => {
          const raw = e.target.value;
          if (raw.includes(",")) {
            const parts = raw.split(",");
            add(splitEntries(parts.slice(0, -1).join(",")));
            setText(parts[parts.length - 1]);
          } else {
            setText(raw);
            setActive(0);
          }
          setOpen(true);
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          const list = open ? shown : [];
          if (e.key === "ArrowDown" && list.length) return e.preventDefault(), setActive((active + 1) % list.length);
          if (e.key === "ArrowUp" && list.length) return e.preventDefault(), setActive((active - 1 + list.length) % list.length);
          if (e.key === "Enter") {
            e.preventDefault();
            // Enter takes the highlighted suggestion; text matching none (or a comma) goes in as typed.
            if (list[active]) add([list[active].value]);
            else if (text.trim()) add(splitEntries(text));
            return;
          }
          if (e.key === "Escape") return setOpen(false);
          if (e.key === "Backspace" && !text && values.length) remove(values[values.length - 1]);
        }}
      />
      {suggest && (
        <Popover anchor={wrap} open={open && shown.length > 0} onClose={() => setOpen(false)} align="stretch" className="menu-pop">
          <div className="menu-list chip-input-list" role="listbox">
            {shown.map((s, i) => (
              <div
                key={s.value}
                role="option"
                aria-selected={i === active}
                className={`menu-item ${i === active ? "active" : ""}`}
                onMouseEnter={() => setActive(i)}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => add([s.value])}
              >
                <span className="menu-item-text">
                  <span className="menu-item-label">
                    {s.label}
                    {s.serves && <span className="chip-input-serves">{t("provx.servesModel")}</span>}
                  </span>
                  <span className="menu-item-desc mono">
                    {s.value}
                    {s.detail ? ` · ${s.detail}` : ""}
                  </span>
                </span>
              </div>
            ))}
          </div>
        </Popover>
      )}
    </div>
  );
}
