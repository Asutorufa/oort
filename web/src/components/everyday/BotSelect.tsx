import { useRef, useState } from "react";
import type { Preset } from "../../api/types";
import { ChevronDown } from "../../brand/Icons";
import { useT } from "../../i18n";
import { botName } from "../../lib/bots";
import { PickList, Popover } from "../ui";
import { BotAvatar } from "./BotAvatar";

/** The composer's "Maya ▾" picker (#255): which bot a new conversation talks to. */
export function BotSelect({ bots, value, onChange }: { bots: Preset[]; value: string | null; onChange: (id: string | null) => void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  if (bots.length === 0) return null;
  const current = bots.find((b) => b.id === value);
  const name = current ? botName(current) : t("bots.noBot");
  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  return (
    <>
      <button
        ref={button}
        type="button"
        className={`select-trigger tool ev-bot-pick ${open ? "open" : ""}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`${t("bots.pick")}: ${name}`}
        title={t("bots.pick")}
        onClick={() => (open ? close() : setOpen(true))}
      >
        {current && (
          <span className="select-icon">
            <BotAvatar bot={current} size={18} />
          </span>
        )}
        <span className="select-value">{name}</span>
        <span className="select-chev">
          <ChevronDown size={12} />
        </span>
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" align="end" role="dialog" className="tools-pop bot-pop">
        <PickList
          label={t("bots.pick")}
          placeholder={t("bots.search")}
          value={current?.id ?? ""}
          onPick={(id) => {
            onChange(id || null);
            close();
          }}
          items={[
            { value: "", label: t("bots.noBot"), description: t("bots.noBotHint") },
            ...bots.map((b) => ({ value: b.id, label: botName(b), description: b.bio || undefined, icon: <BotAvatar bot={b} size={20} /> })),
          ]}
        />
      </Popover>
    </>
  );
}
