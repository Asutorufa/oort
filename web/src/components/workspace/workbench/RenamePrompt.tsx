import { useState, type CSSProperties } from "react";
import { Spinner } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { NO_AUTOFILL_PROPS } from "../../../lib/noAutofill";

/** Asks for the new name of a symbol, next to it. */
export function RenamePrompt({
  symbol,
  style,
  onRename,
  onClose,
}: {
  symbol: string;
  style: CSSProperties;
  /** Resolves to whether it was renamed; the prompt stays open otherwise. */
  onRename: (newName: string) => Promise<boolean>;
  onClose: () => void;
}) {
  const t = useT();
  const [name, setName] = useState(symbol);
  const [running, setRunning] = useState(false);
  const submit = async () => {
    const next = name.trim();
    if (running || !next) return;
    if (next === symbol) {
      onClose();
      return;
    }
    setRunning(true);
    if (await onRename(next)) onClose();
    else setRunning(false);
  };
  return (
    <form
      className="wb-rename-pop"
      style={style}
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <input
        autoFocus
        type="text"
        {...NO_AUTOFILL_PROPS}
        className="mono"
        aria-label={t("wb.renameSymbol")}
        value={name}
        readOnly={running}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setName(e.target.value)}
        onBlur={() => !running && onClose()}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onClose();
          }
        }}
      />
      {running ? <Spinner size={12} /> : <span className="wb-ctx-kbd">↵</span>}
    </form>
  );
}
