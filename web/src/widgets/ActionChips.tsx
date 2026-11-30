import { useMemo, useState } from "react";
import { CheckIcon } from "../brand/Icons";
import { useT } from "../i18n";
import type { WidgetProps } from "./protocol";

interface Chip {
  label: string;
  prompt?: string;
  command?: "compact" | string;
}

/** One-click next steps: a prompt to send, or a command such as compaction. Reusable across turns by default. */
export function ActionChips({ spec, laterUserTexts, actions, disabled, busy }: WidgetProps) {
  const chips = useMemo(() => (spec.data.chips as Chip[]) ?? [], [spec.data.chips]);
  const singleSelect = spec.data.single_select === true;
  const [picked, setPicked] = useState<number[]>([]);
  const [sendingIdx, setSendingIdx] = useState<number | null>(null);
  const t = useT();

  const visited = useMemo(() => {
    const set = new Set<number>(picked);
    chips.forEach((c, i) => {
      const target = c.prompt ?? (c.command ? null : c.label);
      if (target && laterUserTexts.includes(target)) set.add(i);
    });
    return set;
  }, [chips, laterUserTexts, picked]);

  const lastPicked = picked.length > 0 ? picked[picked.length - 1] : null;
  const lockedSingle = singleSelect && visited.size > 0;
  const blocked = !!disabled || !!busy || sendingIdx !== null || lockedSingle;

  const run = async (c: Chip, i: number) => {
    setSendingIdx(i);
    try {
      if (c.command === "compact") await actions.compact();
      else await actions.prompt(c.prompt ?? c.label);
      setPicked((prev) => [...prev.filter((x) => x !== i), i]);
    } finally {
      setSendingIdx(null);
    }
  };

  return (
    <div className="chips-widget">
      {spec.title && <div className="chips-title">{spec.title}</div>}
      <div className="chips">
        {chips.map((c, i) => {
          const isVisited = visited.has(i);
          const isChosen = lastPicked === i || (singleSelect && isVisited);
          const isSending = sendingIdx === i;
          return (
            <button
              key={i}
              type="button"
              className={`chip-btn ${isChosen ? "chosen" : isVisited ? "visited" : ""}`}
              disabled={blocked}
              title={busy && !lockedSingle ? t("widget.waitingTurn") : undefined}
              onClick={() => void run(c, i)}
            >
              {isVisited && !isSending && <CheckIcon size={12} />}
              {c.command === "compact" ? "⇣ " : ""}
              {isSending ? t("widget.sending") : c.label}
            </button>
          );
        })}
      </div>
    </div>
  );
}
