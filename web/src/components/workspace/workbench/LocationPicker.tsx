import { useEffect, useRef, useState, type CSSProperties } from "react";
import type { DefinitionLocation } from "../../../api/workspaceLsp";
import { XIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import type { LocationPickerState } from "./editorCode";

/** Rows mounted at a time. */
const PAGE = 50;

const HEADING = {
  definition: "wb.definitionsCount",
  references: "wb.referencesCount",
  implementation: "wb.implementationsCount",
  type_definition: "wb.typeDefinitionsCount",
  incoming_calls: "wb.incomingCallsCount",
  outgoing_calls: "wb.outgoingCallsCount",
} as const;

/** Popover to choose between several definitions, references or calls. */
export function LocationPicker({
  state,
  style,
  onPick,
  onDismiss,
}: {
  state: LocationPickerState;
  style: CSSProperties;
  onPick: (loc: DefinitionLocation) => void;
  /** `refocus`: the user is done with the keyboard here. */
  onDismiss: (refocus: boolean) => void;
}) {
  const t = useT();
  const { items } = state;
  const [index, setIndex] = useState(0);
  const [shown, setShown] = useState(PAGE);
  const boxRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setIndex(0);
    setShown(PAGE);
    boxRef.current?.focus({ preventScroll: true });
  }, [state]);

  useEffect(() => {
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [index]);

  const select = (next: number) => {
    const i = Math.max(0, Math.min(items.length - 1, next));
    if (i >= shown) setShown(Math.ceil((i + 1) / PAGE) * PAGE);
    setIndex(i);
  };

  const count = `${items.length}${state.truncated ? "+" : ""}`;
  return (
    <div
      ref={boxRef}
      className="wb-def-pop"
      style={style}
      tabIndex={-1}
      onKeyDown={(e) => {
        const move = { ArrowDown: 1, ArrowUp: -1, PageDown: 8, PageUp: -8 }[e.key];
        if (move !== undefined) select(index + move);
        else if (e.key === "Home") select(0);
        else if (e.key === "End") select(items.length - 1);
        else if (e.key === "Escape") onDismiss(true);
        // The buttons of the header and the footer keep their own Enter.
        else if (e.key === "Enter" && e.target === e.currentTarget) onPick(items[index]);
        else return;
        e.preventDefault();
        e.stopPropagation();
      }}
    >
      <div className="wb-def-head">
        <span>
          {t(HEADING[state.kind], { count })}
          {state.heuristic && <span className="wb-def-note"> · {t("wb.textSearch")}</span>}
        </span>
        <button type="button" className="wb-icon-btn" aria-label={t("wb.dismiss")} onClick={() => onDismiss(true)}>
          <XIcon size={12} />
        </button>
      </div>
      <div ref={listRef} className="wb-def-list" role="listbox" aria-label={t(HEADING[state.kind], { count })}>
        {items.slice(0, shown).map((loc, i) => (
          <button
            key={`${loc.root}:${loc.path}:${loc.line}:${loc.col}`}
            type="button"
            role="option"
            tabIndex={-1}
            aria-selected={i === index}
            className="wb-def-item"
            onClick={() => onPick(loc)}
          >
            <span className="wb-def-loc mono">
              {loc.label && <span className="wb-def-label">{loc.label} </span>}
              {loc.root && loc.root !== "__external__" ? `${loc.root}/` : ""}
              {loc.path}:{loc.line}
            </span>
            {loc.preview && <span className="wb-def-preview mono">{loc.preview}</span>}
          </button>
        ))}
        {items.length > shown && (
          <button type="button" className="wb-def-more" onClick={() => setShown(shown + PAGE)}>
            {t("wb.showMore", { count: items.length - shown })}
          </button>
        )}
      </div>
    </div>
  );
}
