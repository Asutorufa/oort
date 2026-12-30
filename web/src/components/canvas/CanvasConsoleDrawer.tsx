import { AlertIcon, ChevronDown } from "../../brand/Icons";
import { useT } from "../../i18n";
import { Collapse } from "../ui";

export interface ConsoleEntry {
  id: number;
  level: "log" | "info" | "warn" | "error";
  message: string;
}

export function CanvasConsoleDrawer({
  logs,
  errorCount,
  open,
  onToggle,
  onFixWithAgent,
  onClear,
}: {
  logs: ConsoleEntry[];
  errorCount: number;
  open: boolean;
  onToggle: () => void;
  onFixWithAgent: () => void;
  onClear: () => void;
}) {
  const t = useT();
  return (
    <div className={`canvas-console ${open ? "open" : ""}`}>
      <div className="canvas-console-bar">
        <button type="button" className="canvas-console-toggle" onClick={onToggle}>
          <span className={`canvas-console-chev ${open ? "open" : ""}`}>
            <ChevronDown size={12} />
          </span>
          <span>{t("canvas.console")}</span>
          {logs.length > 0 && <span className="canvas-console-count">{logs.length}</span>}
          {errorCount > 0 && (
            <span className="canvas-console-err-badge">
              <AlertIcon size={11} />
              {errorCount}
            </span>
          )}
        </button>
        <div className="canvas-console-actions">
          {errorCount > 0 && (
            <button type="button" className="canvas-fix-btn" onClick={onFixWithAgent}>
              {t("canvas.fixWithAgent")}
            </button>
          )}
          {logs.length > 0 && (
            <button type="button" className="text-btn" onClick={onClear}>
              {t("canvas.consoleClear")}
            </button>
          )}
        </div>
      </div>

      <Collapse open={open}>
        <div className="canvas-console-body">
          {logs.length === 0 ? (
            <div className="canvas-console-empty">{t("canvas.consoleEmpty")}</div>
          ) : (
            logs.map((entry) => (
              <div key={entry.id} className={`canvas-console-row ${entry.level}`}>
                <span className="canvas-console-lvl">{entry.level}</span>
                <span className="canvas-console-msg">{entry.message}</span>
              </div>
            ))
          )}
        </div>
      </Collapse>
    </div>
  );
}
