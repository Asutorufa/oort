import { useEffect, useMemo, useRef, useState } from "react";
import { errorText } from "../../../api";
import type { SymbolEntry } from "../../../api/workspaceLsp";
import { Spinner } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { NO_AUTOFILL_PROPS } from "../../../lib/noAutofill";

const SEARCH_MS = 250;
/** Rows shown; narrowing the text finds the rest. */
const MAX_ROWS = 100;

/**
 * Jumps to a symbol: the outline of the open file, or with a leading `#` the symbols of the whole
 * project.
 */
export function SymbolPalette({
  canOutline,
  canSearch,
  load,
  onPick,
  onClose,
}: {
  canOutline: boolean;
  canSearch: boolean;
  load: (query: string | null, signal: AbortSignal) => Promise<SymbolEntry[]>;
  onPick: (symbol: SymbolEntry) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [text, setText] = useState(canOutline ? "" : "#");
  const [found, setFound] = useState<SymbolEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [index, setIndex] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  const loadRef = useRef(load);
  loadRef.current = load;

  const project = canSearch && text.startsWith("#");
  const filter = (project ? text.slice(1) : text).trim();
  /** What the server is asked for: the outline is filtered here. */
  const query = project ? filter : null;

  useEffect(() => {
    setFound(null);
    setError(null);
    if (query === "") return;
    const ctl = new AbortController();
    const timer = window.setTimeout(
      () => {
        loadRef.current(query, ctl.signal).then(
          (symbols) => !ctl.signal.aborted && setFound(symbols),
          (e: unknown) => !ctl.signal.aborted && setError(errorText(e)),
        );
      },
      query === null ? 0 : SEARCH_MS,
    );
    return () => {
      window.clearTimeout(timer);
      ctl.abort();
    };
  }, [query]);

  const rows = useMemo(() => {
    const needle = filter.toLowerCase();
    const all = found ?? [];
    return (project || !needle ? all : all.filter((s) => s.name.toLowerCase().includes(needle))).slice(0, MAX_ROWS);
  }, [found, filter, project]);

  useEffect(() => setIndex(0), [text]);
  useEffect(() => {
    listRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [index]);

  const waiting = !found && !error && query !== "";
  return (
    <div
      className="wb-symbols"
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) onClose();
      }}
    >
      <div className="wb-symbols-input">
        <input
          autoFocus
          type="text"
          {...NO_AUTOFILL_PROPS}
          role="combobox"
          aria-expanded
          aria-controls="wb-symbols-list"
          aria-label={t("wb.goToSymbol")}
          placeholder={canSearch ? t("wb.symbolsPlaceholder") : t("wb.goToSymbol")}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "ArrowDown") setIndex(Math.min(rows.length - 1, index + 1));
            else if (e.key === "ArrowUp") setIndex(Math.max(0, index - 1));
            else if (e.key === "Enter") {
              if (rows[index]) onPick(rows[index]);
            } else if (e.key === "Escape") onClose();
            else return;
            e.preventDefault();
            e.stopPropagation();
          }}
        />
        {waiting && <Spinner size={12} />}
      </div>
      <div ref={listRef} id="wb-symbols-list" className="wb-def-list" role="listbox">
        {rows.map((s, i) => (
          <button
            key={`${s.root}:${s.path}:${s.line}:${s.col}:${s.name}`}
            type="button"
            role="option"
            tabIndex={-1}
            aria-selected={i === index}
            className="wb-def-item wb-symbol"
            style={!project && !filter ? { paddingLeft: 8 + Math.min(s.depth, 8) * 14 } : undefined}
            onPointerDown={(e) => e.preventDefault()}
            onClick={() => onPick(s)}
          >
            <span className="wb-symbol-kind">{s.kind}</span>
            <span className="wb-symbol-name mono">{s.name}</span>
            <span className="wb-def-preview mono">{project ? `${s.path}:${s.line}` : s.container}</span>
          </button>
        ))}
        {(error || (found && rows.length === 0)) && (
          <div className="wb-symbols-empty">{error ?? t("wb.noSymbols")}</div>
        )}
      </div>
    </div>
  );
}
