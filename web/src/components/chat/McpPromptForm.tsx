import type { CommandInfo } from "../../api/types";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

/** An MCP prompt picked from the `/` menu whose arguments are being filled in. */
export interface ActivePrompt {
  cmd: CommandInfo;
  values: Record<string, string>;
  busy: boolean;
  error: string | null;
}

export function McpPromptForm({ prompt, onValue, onSubmit, onClose }: {
  prompt: ActivePrompt;
  onValue: (name: string, value: string) => void;
  onSubmit: (how: "expand" | "send") => void;
  onClose: () => void;
}) {
  const t = useT();
  return (
    <div className="mcp-prompt-popover" role="dialog" aria-label={t("composer.promptArgsTitle")}>
      <div className="mcp-prompt-popover-head">
        <div className="mcp-prompt-popover-title">
          <div className="mcp-prompt-popover-name-row">
            <span className="mcp-prompt-popover-name">/{prompt.cmd.name}</span>
            {prompt.cmd.server && <span className="mcp-badge-server accent">{prompt.cmd.server}</span>}
          </div>
          {prompt.cmd.description && <p className="mcp-prompt-popover-desc">{prompt.cmd.description}</p>}
        </div>
        <button
          type="button"
          className="mcp-prompt-popover-close"
          aria-label={t("common.close")}
          onClick={onClose}
        >
          <XIcon size={14} stroke={2} />
        </button>
      </div>
      <div className="mcp-prompt-args-grid">
        {(prompt.cmd.arguments ?? []).map((arg, idx, arr) => (
          <div
            key={arg.name}
            className={`mcp-prompt-arg-field ${!arg.required && arr.length % 2 === 1 && idx === arr.length - 1 ? "full" : ""}`}
          >
            <label htmlFor={`mcp-arg-${arg.name}`}>
              {arg.name}{" "}
              {arg.required ? (
                <span className="mcp-prompt-arg-req">*</span>
              ) : (
                <span className="mcp-prompt-arg-opt">{t("composer.promptOptional")}</span>
              )}
            </label>
            <input
              id={`mcp-arg-${arg.name}`}
              type="text"
              autoFocus={idx === 0}
              value={prompt.values[arg.name] ?? ""}
              placeholder={arg.description ?? ""}
              disabled={prompt.busy}
              onChange={(e) => onValue(arg.name, e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  onSubmit("expand");
                }
              }}
            />
          </div>
        ))}
      </div>
      {prompt.error && <div className="error-text">{prompt.error}</div>}
      <div className="mcp-prompt-popover-foot">
        <span className="mcp-prompt-popover-hint">{t("composer.promptResolvesVia")}</span>
        <div className="mcp-prompt-popover-actions">
          <button
            type="button"
            className="btn small"
            disabled={prompt.busy}
            onClick={() => onSubmit("expand")}
          >
            {prompt.busy ? t("composer.promptLoading") : t("composer.promptExpand")}
          </button>
          <button
            type="button"
            className="btn primary small"
            disabled={prompt.busy}
            onClick={() => onSubmit("send")}
          >
            {t("composer.promptSend")}
          </button>
        </div>
      </div>
    </div>
  );
}
