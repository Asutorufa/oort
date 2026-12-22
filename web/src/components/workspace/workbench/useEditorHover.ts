import { useCallback, useEffect, useRef, useState } from "react";
import type { LspDiagnostic } from "../../../api/workspaceLsp";
import { diagnosticsAt, findWordInLine } from "./codeNav";
import type { CodePosition } from "./editorCode";

/** Rest of the pointer before anything is looked up. */
const HOVER_MS = 300;
/** Time to move from the symbol into the card. */
const LEAVE_MS = 220;

export interface HoverState {
  line: number;
  /** Horizontal client position the card belongs to; none for a gutter mark. */
  clientX?: number;
  contents: string | null;
  diagnostics: LspDiagnostic[];
}

/**
 * The hover card. Moving the pointer only restarts a timer: positions are measured and the server
 * is asked once it rests on a symbol, and an answer for a symbol it has left is dropped.
 */
export function useEditorHover({
  locate,
  lookup,
  diagnostics,
}: {
  /** The character under a client position. */
  locate: (x: number, y: number) => { line: number; col0: number; lineText: string } | null;
  /** Asks the language server; `undefined` when it has no hover. */
  lookup?: (at: CodePosition, signal: AbortSignal) => Promise<string | null>;
  diagnostics: readonly LspDiagnostic[];
}) {
  const [hover, setHover] = useState<HoverState | null>(null);
  const timer = useRef<number | null>(null);
  const leaving = useRef<number | null>(null);
  const request = useRef<AbortController | null>(null);
  /** The symbol the card or the running request is for. */
  const target = useRef<string | null>(null);
  const latest = useRef({ locate, lookup, diagnostics });
  latest.current = { locate, lookup, diagnostics };

  const clear = (ref: { current: number | null }) => {
    if (ref.current !== null) window.clearTimeout(ref.current);
    ref.current = null;
  };

  const dismiss = useCallback(() => {
    clear(timer);
    clear(leaving);
    request.current?.abort();
    request.current = null;
    target.current = null;
    setHover(null);
  }, []);
  useEffect(() => dismiss, [dismiss]);

  const rest = async (x: number, y: number) => {
    const { locate: at, lookup: ask, diagnostics: known } = latest.current;
    const pos = at(x, y);
    const word = pos && findWordInLine(pos.lineText, pos.col0);
    const found = pos ? diagnosticsAt(known, pos.line, pos.col0 + 1) : [];
    if (!pos || (!word && found.length === 0)) {
      if (target.current) dismiss();
      return;
    }
    const key = `${pos.line}:${word ? word.start : `@${pos.col0}`}`;
    if (key === target.current) {
      clear(leaving);
      return;
    }
    dismiss();
    target.current = key;
    const show = (contents: string | null) =>
      setHover({ line: pos.line, clientX: x, contents, diagnostics: found });
    if (found.length > 0) show(null);
    if (!word || !ask) return;
    const ctl = new AbortController();
    request.current = ctl;
    try {
      const contents = await ask(
        { line: pos.line, col: pos.col0 + 1, symbol: word.text, lineText: pos.lineText },
        ctl.signal,
      );
      if (!ctl.signal.aborted && contents) show(contents);
    } catch {
      // Nothing to show.
    }
  };

  const leave = useCallback(() => {
    clear(timer);
    if (target.current === null || leaving.current !== null) return;
    leaving.current = window.setTimeout(dismiss, LEAVE_MS);
  }, [dismiss]);

  return {
    hover,
    dismiss,
    leave,
    /** The pointer moved over the code. */
    move: (x: number, y: number) => {
      clear(timer);
      // Back from the card: `rest` decides whether it stays.
      clear(leaving);
      timer.current = window.setTimeout(() => void rest(x, y), HOVER_MS);
    },
    /** Shows the diagnostics of a line. */
    showLine: (line: number) => {
      dismiss();
      const found = diagnosticsAt(diagnostics, line);
      if (found.length === 0) return;
      target.current = `line:${line}`;
      setHover({ line, contents: null, diagnostics: found });
    },
    /** The pointer is on the card. */
    keep: useCallback(() => {
      clear(timer);
      clear(leaving);
    }, []),
  };
}
