import type { RefObject } from "react";
import { NO_AUTOFILL_PROPS } from "../../../lib/noAutofill";

export function EditorFindBar({
  inputRef,
  readOnly,
  query,
  onQueryChange,
  replacement,
  onReplacementChange,
  onFind,
  onReplaceAll,
  onClose,
}: {
  inputRef: RefObject<HTMLInputElement | null>;
  readOnly: boolean;
  query: string;
  onQueryChange: (query: string) => void;
  replacement: string;
  onReplacementChange: (replacement: string) => void;
  onFind: (forward: boolean) => void;
  onReplaceAll: () => void;
  /** `refocus`: back to the code. */
  onClose: (refocus: boolean) => void;
}) {
  return (
    <div className="wb-find-bar">
      <input
        ref={inputRef}
        type="text"
        {...NO_AUTOFILL_PROPS}
        value={query}
        onChange={(e) => onQueryChange(e.target.value)}
        placeholder="Find…"
        onKeyDown={(e) => {
          if (e.key === "Enter") onFind(!e.shiftKey);
          if (e.key === "Escape") onClose(true);
        }}
      />
      {!readOnly && (
        <input
          type="text"
          {...NO_AUTOFILL_PROPS}
          value={replacement}
          onChange={(e) => onReplacementChange(e.target.value)}
          placeholder="Replace…"
        />
      )}
      <button type="button" className="wb-btn-outline" onClick={() => onFind(false)}>
        ↑
      </button>
      <button type="button" className="wb-btn-outline" onClick={() => onFind(true)}>
        ↓
      </button>
      {!readOnly && (
        <button type="button" className="wb-btn-outline" onClick={onReplaceAll}>
          All
        </button>
      )}
      <button type="button" className="wb-icon-btn" onClick={() => onClose(false)}>
        ×
      </button>
    </div>
  );
}
