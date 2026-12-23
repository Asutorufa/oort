import { parseSandboxRun, type SandboxRun } from "../../api/sandbox";
import type { ToolCall, ToolResult } from "../../api/types";
import { AlertIcon, LockIcon, TerminalIcon } from "../../brand/Icons";
import { useI18n, type Key } from "../../i18n";
import { commandHeadline, parseCommandResult } from "../../lib/commandResult";
import { AnsiOutput } from "./AnsiOutput";
import { ToolCard, type ToolStatus } from "./ToolCard";
import { FullOutput, useFullOutput } from "./ToolResultBody";

const BADGE: Record<SandboxRun["network"], Key> = {
  offline: "sandbox.badge.offline",
  network: "sandbox.badge.network",
  domains: "sandbox.badge.domains",
  unsandboxed: "sandbox.badge.unsandboxed",
};

interface Args {
  command?: unknown;
  cwd?: unknown;
  root?: unknown;
  background?: unknown;
}

const trimEnd = (s: string) => s.replace(/\n+$/, "");

/** A `run_command` call: the command as the row, its stdout / stderr as the panel. */
export function CommandCard({
  sessionId,
  call,
  result,
  running,
  awaitingApproval,
  ms,
  liveOutput,
  termId,
  onOpenTerminal,
  onPrompt,
  compact,
}: {
  sessionId: string;
  call: ToolCall;
  result?: ToolResult;
  running: boolean;
  awaitingApproval?: boolean;
  ms?: number;
  liveOutput?: string;
  termId?: string | null;
  onOpenTerminal?: (termId: string) => void;
  onPrompt?: (text: string) => Promise<void>;
  compact?: boolean;
}) {
  const { t, fmt } = useI18n();
  const state: ToolStatus = result ? (result.is_error ? "error" : "ok") : running ? "running" : "pending";
  const args = (call.arguments ?? {}) as Args;
  const command = typeof args.command === "string" ? args.command : "";
  const full = useFullOutput(sessionId, result);
  const content = full.content ?? result?.content ?? "";
  const sbx = parseSandboxRun(result?.content);
  const parsed = parseCommandResult(content);

  const where = [typeof args.root === "string" ? args.root : null, typeof args.cwd === "string" ? args.cwd : null].filter(Boolean).join(" / ");
  const context = [where || null, sbx && sbx.driver !== "none" ? sbx.driver : null].filter(Boolean).join(" · ");

  let status;
  if (parsed?.timedOut) status = <span className="tl-exit">{t("cmd.timedOut")}</span>;
  else if (parsed && parsed.exitCode !== 0) status = <span className="tl-exit">{t("cmd.exit", { code: String(parsed.exitCode) })}</span>;
  else if (state === "error") status = <span className="tl-exit">{t("common.error")}</span>;

  const retry = sbx?.blocked && result?.is_error && command && onPrompt;

  let body;
  if (!result) body = <div className="tl-empty">{state === "pending" ? t(awaitingApproval ? "cmd.awaiting" : "thread.toolPending") : t("cmd.noOutput")}</div>;
  else if (!parsed) body = <AnsiOutput className="tl-out" text={content.trim() || t("cmd.noOutput")} />;
  else if (!parsed.stdout && !parsed.stderr) body = <div className="tl-empty">{t("cmd.noOutput")}</div>;
  else
    body = (
      <div className="tl-scroll">
        {parsed.stdout && <AnsiOutput className="tl-out" text={trimEnd(parsed.stdout)} />}
        {parsed.stderr && <AnsiOutput className={`tl-out ${state === "error" ? "failed" : ""}`} text={trimEnd(parsed.stderr)} />}
      </div>
    );

  return (
    <ToolCard
      state={state}
      icon={<TerminalIcon size={14} />}
      name={commandHeadline(command) || call.name}
      meta={ms != null ? fmt.ms(ms) : undefined}
      liveOutput={liveOutput}
      defaultOpen={state === "error"}
      compact={compact}
      hint={compact ? commandHeadline(command) : undefined}
      status={status}
      badge={
        <>
          {args.background === true && <span className="tl-chip">{t("cmd.background")}</span>}
          {sbx && (
            <span className={`tl-sbx ${sbx.network === "unsandboxed" ? "warn" : ""}`}>
              {sbx.network === "unsandboxed" ? <AlertIcon size={12} /> : <LockIcon size={12} />}
              {t(BADGE[sbx.network])}
            </span>
          )}
        </>
      }
      context={context}
      raw={{ input: call.arguments, result: result?.content }}
      action={
        <>
          {retry && sbx?.blocked === "network" && (
            <button type="button" className="tl-link" onClick={() => void onPrompt(t("sandbox.allowNetworkPrompt", { command }))}>
              {t("cmd.retryWithNetwork")} →
            </button>
          )}
          {retry && (
            <button type="button" className="tl-link" onClick={() => void onPrompt(t("sandbox.retryUnsandboxedPrompt", { command }))}>
              {t("sandbox.retryUnsandboxed")} →
            </button>
          )}
          {termId && onOpenTerminal && (
            <button type="button" className="tl-link" onClick={() => onOpenTerminal(termId)} title={t("term.openInTerminal")}>
              <TerminalIcon size={11} />
              {t("term.openInTerminal")}
            </button>
          )}
        </>
      }
      footer={
        <>
          {parsed?.notes && <div className="tl-notes">{parsed.notes}</div>}
          <FullOutput state={full} />
        </>
      }
    >
      {command.includes("\n") && <pre className="tl-script">{command}</pre>}
      {body}
    </ToolCard>
  );
}
