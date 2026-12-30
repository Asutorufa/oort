import { useState } from "react";
import { StickerPackPreview, StickerPreview } from "../stickers/ApprovalPreviews";
import { approvalRules, suggestRuleForCall, type ApprovalMatchType } from "../../api/approvalRules";
import { errorText } from "../../api/client";
import type { ApprovalPreview, PendingApproval, ToolCall, ToolResult } from "../../api/types";
import { DiffView } from "../../widgets/ApprovalDiff";
import { DecisionFooter } from "./Decision";
import { SandboxBadge } from "./SandboxBadge";
import { ServerIcon } from "../../brand/Icons";
import { JsonView } from "../common";
import { Select } from "../ui";
import { Markdown } from "./LazyMarkdown";
import { useT, type Key, type T } from "../../i18n";
import { shownCall } from "../../lib/toolCall";
import { ElicitationCard, type Elicitation } from "./ElicitationCard";

// ----- ask_user ------------------------------------------------------------------------------

interface Question {
  question: string;
  kind?: "single" | "multiple" | "text";
  options?: string[];
  placeholder?: string;
}

/** A structured question from the agent; answering resumes the turn. */
export function AskUserCard(props: {
  call: ToolCall;
  pending: boolean;
  result?: ToolResult;
  onAnswer: (content: string) => Promise<void>;
  onSkip?: () => Promise<void>;
}) {
  // An ACP agent's `elicitation/create` comes as an `ask_user` call with the schema or URL.
  const { onSkip, ...rest } = props;
  const elicitation = (props.call.arguments as { elicitation?: Elicitation } | null)?.elicitation;
  return elicitation ? <ElicitationCard {...rest} elicitation={elicitation} /> : <QuestionCard {...rest} onSkip={onSkip} />;
}

function QuestionCard({
  call,
  pending,
  result,
  onAnswer,
  onSkip,
}: {
  call: ToolCall;
  pending: boolean;
  result?: ToolResult;
  onAnswer: (content: string) => Promise<void>;
  onSkip?: () => Promise<void>;
}) {
  const t = useT();
  const q = (call.arguments ?? {}) as Question;
  const options = q.options ?? [];
  const kind = q.kind ?? (options.length ? "single" : "text");
  const [picked, setPicked] = useState<string[]>([]);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const answered = result && !result.is_error ? result.content : null;
  const value = kind === "text" ? text.trim() : kind === "multiple" ? picked.join(", ") : picked[0] ?? "";
  const send = async (v: string) => {
    if (!v) return;
    setSending(true);
    try {
      await onAnswer(v);
    } finally {
      setSending(false);
    }
  };
  const skip = async () => {
    if (!onSkip) return;
    setSending(true);
    try {
      await onSkip();
    } finally {
      setSending(false);
    }
  };

  return (
    <section className={`widget ask ${answered ? "answered" : ""}`} data-pending={pending && !answered ? "" : undefined}>
      <header className="widget-head">
        <h4>{q.question}</h4>
        <span className="spacer" />
        {pending && !answered && !result?.is_error && onSkip && (
          <button type="button" className="text-btn" disabled={sending} onClick={() => void skip()}>
            {t("common.dismiss")}
          </button>
        )}
        {answered ? <span className="pill ok">{t("ask.answered")}</span> : pending ? <span className="pill warn">{t("ask.waiting")}</span> : null}
      </header>
      <div className="widget-body">
        {answered ? (
          <div className="answer">{answered}</div>
        ) : result?.is_error ? (
          <div className="muted">{t("ask.notAnswered", { reason: result.content })}</div>
        ) : (
          <>
            {kind !== "text" && (
              <div className="ask-options">
                {options.map((o) => {
                  const on = picked.includes(o);
                  return (
                    <button
                      key={o}
                      className={`chip-btn ${on ? "chosen" : ""}`}
                      disabled={!pending || sending}
                      onClick={() => {
                        if (kind === "single") send(o);
                        else setPicked(on ? picked.filter((x) => x !== o) : [...picked, o]);
                      }}
                    >
                      {kind === "multiple" && <span className="check-box">{on ? "☑" : "☐"}</span>}
                      {o}
                    </button>
                  );
                })}
              </div>
            )}
            {(kind === "text" || kind === "multiple") && (
              <div className="wactions">
                {kind === "text" && (
                  <input
                    className="reason"
                    value={text}
                    disabled={!pending || sending}
                    placeholder={q.placeholder ?? t("ask.placeholder")}
                    onChange={(e) => setText(e.target.value)}
                    onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && send(value)}
                  />
                )}
                <button className="btn primary" disabled={!pending || sending || !value} onClick={() => send(value)}>
                  {t("ask.submit")}
                </button>
              </div>
            )}
          </>
        )}
      </div>
    </section>
  );
}

// ----- approvals -----------------------------------------------------------------------------

const TITLE: Record<string, Key> = {
  write_file: "approval.title.write_file",
  edit_file: "approval.title.write_file",
  run_command: "approval.title.run_command",
  save_skill: "approval.title.save_skill",
  configure_mcp_server: "approval.title.configure_mcp_server",
  save_sticker_pack: "stickers.approval.titlePack",
  save_sticker: "stickers.approval.titleSticker",
};

/** `/home/me/projects/x` → `~/…/projects/x` style: the last two segments are what matter. */
function shortPath(t: T, p: string | null | undefined): string {
  if (!p) return t("approval.cwd");
  const parts = p.split("/").filter(Boolean);
  return parts.length <= 2 ? p : `…/${parts.slice(-2).join("/")}`;
}

/** The machine a call runs on when it is not this one (#100, #322). */
function remoteOf(t: T, p: ApprovalPreview): { host: string; node: boolean; label: string } | null {
  if ("ssh_host" in p && p.ssh_host) return { host: p.ssh_host, node: false, label: t("ssh.root.badge", { host: p.ssh_host }) };
  if ("remote_node" in p && p.remote_node) return { host: p.remote_node, node: true, label: t("node.badge", { host: p.remote_node }) };
  return null;
}

function Preview({ p }: { p: ApprovalPreview }) {
  const t = useT();
  const remote = remoteOf(t, p);
  switch (p.kind) {
    case "diff":
      return (
        <>
          <div className="diff-meta">
            <code className="chip" title={p.root_display ?? undefined}>{p.path}</code>
            {p.created && <span className="pill">{t("approval.newFile")}</span>}
            {remote && (
              <span className="ssh-badge" title={p.root_display ?? undefined}>
                <ServerIcon size={11} />
                {remote.label}
              </span>
            )}
          </div>
          <DiffView diff={p.diff || t("approval.noChanges")} />
        </>
      );
    case "command":
      return (
        <div className="cmd-block">
          <div className="cmd-meta">
            <span className="cmd-cwd" title={p.cwd ?? ""}>
              {remote ? `${p.root ? `root: ${p.root} ` : ""}(${p.cwd ?? ""})` : shortPath(t, p.cwd)}
            </span>
            <span>·</span>
            <span>{t("approval.maxTime", { secs: p.timeout_secs })}</span>
            {remote && (
              <>
                <span className="spacer" />
                <span className="ssh-badge">
                  <ServerIcon size={11} />
                  {remote.label}
                </span>
              </>
            )}
            {!remote && p.sandbox?.enabled && (
              <>
                <span className="spacer" />
                <SandboxBadge network={p.sandbox.network} driver={p.sandbox.driver} />
              </>
            )}
          </div>
          <pre>{p.command}</pre>
        </div>
      );
    case "skill":
      return (
        <div className="skill-preview compact">
          <div className="row">
            <b className="mono">/{p.name}</b>
            {p.update && <span className="pill warn">{t("approval.overwrite")}</span>}
            {p.execution_mode === "subagent" && <span className="pill">Subagent</span>}
            {p.argument_hint && <code className="chip">{p.argument_hint}</code>}
          </div>
          {p.overrides_file && <div className="note">{t("approval.skill.overridesFile", { path: p.overrides_file })}</div>}
          {p.diff ? (
            <div className="skill-change">
              {p.tools_added.length > 0 && <div className="note">{t("approval.skill.toolsAdded", { tools: p.tools_added.join(", ") })}</div>}
              {p.tools_removed.length > 0 && <div className="note">{t("approval.skill.toolsRemoved", { tools: p.tools_removed.join(", ") })}</div>}
              <DiffView diff={p.diff} />
              <details>
                <summary>{t("approval.skill.fullText")}</summary>
                <p className="lead">{p.description}</p>
                <Markdown text={p.body} />
              </details>
            </div>
          ) : (
            <>
              <p className="lead">{p.description}</p>
              <Markdown text={p.body} />
            </>
          )}
        </div>
      );
    case "mcp_server":
      return (
        <div className="kv-preview">
          <div>
            <span className="muted">{t("approval.name")}</span> <b className="mono">{p.name}</b>
          </div>
          <div>
            <span className="muted">{t("approval.connection")}</span> {p.transport === "stdio" ? <code>{[p.command, ...p.args].join(" ")}</code> : <code>{p.url}</code>}
          </div>
          {Object.keys(p.headers).length > 0 && <JsonView value={p.headers} />}
          {Object.keys(p.env).length > 0 && <JsonView value={p.env} />}
          <div className="note">{t("approval.mcpNote")}</div>
        </div>
      );
    case "sticker_pack":
      return <StickerPackPreview p={p} />;
    case "sticker":
      return <StickerPreview p={p} />;
    case "error":
      return <div className="error-text">{p.error}</div>;
  }
}

/** Natural-language subtitle for a pending approval (the server's reason is for logs). */
export function approvalSubtitle(t: T, name: string, reason: string): string {
  const byTool: Record<string, Key> = {
    run_command: "approval.reason.run_command",
    write_file: "approval.reason.write_file",
    edit_file: "approval.reason.write_file",
    save_skill: "approval.reason.save_skill",
    configure_mcp_server: "approval.reason.configure_mcp_server",
    save_sticker_pack: "stickers.approval.reason",
    save_sticker: "stickers.approval.reason",
  };
  if (byTool[name]) return t(byTool[name]);
  if (/always_ask/.test(reason)) return t("approval.reason.alwaysAsk");
  if (/side effects/.test(reason)) return t("approval.reason.sideEffects");
  return t("approval.reason.other");
}

const INVARIANT_TOOLS = new Set(["save_skill", "configure_mcp_server", "save_sticker_pack", "save_sticker", "ask_user"]);

/** Approval for a side-effecting call, with a tool-specific preview and quick rule saving. */
export function ApprovalCard({
  pending,
  workspaceRoot,
  onApprove,
  onDeny,
}: {
  pending: PendingApproval;
  workspaceRoot?: string | null;
  onApprove: () => Promise<void>;
  onDeny: (reason: string) => Promise<void>;
}) {
  const { call, preview } = pending;
  const t = useT();
  const shown = shownCall(call);
  // Shown from the moment the server takes the answer until the card leaves.
  const [decided, setDecided] = useState<"approved" | "denied" | null>(null);
  const [ruleMode, setRuleMode] = useState<"allow" | "deny" | null>(null);
  const suggested = suggestRuleForCall(call.name, call.arguments, workspaceRoot);
  const [pattern, setPattern] = useState(suggested.pattern);
  const [matchType, setMatchType] = useState<ApprovalMatchType>(suggested.matchType);
  const [savingRule, setSavingRule] = useState(false);
  const [ruleError, setRuleError] = useState<string | null>(null);
  const canSaveRule = !INVARIANT_TOOLS.has(call.name) && preview?.kind !== "error";
  /** The call targets a root on another machine (#100, #322): local allow rules never apply there. */
  const remote = preview ? remoteOf(t, preview) : null;

  const saveAndAct = async (action: "allow" | "deny") => {
    setSavingRule(true);
    setRuleError(null);
    try {
      await approvalRules.create({
        scope: workspaceRoot ? "workspace" : "global",
        workspace_root: workspaceRoot || undefined,
        tool_name: call.name,
        match_type: matchType,
        pattern: pattern.trim() || suggested.pattern,
        action,
      });
      if (action === "allow") {
        await onApprove();
        setDecided("approved");
      } else {
        await onDeny(`Blocked by persistent deny rule: ${pattern.trim() || suggested.pattern}`);
        setDecided("denied");
      }
      setRuleMode(null);
    } catch (e) {
      setRuleError(errorText(e));
      setSavingRule(false);
    }
  };

  return (
    <section className="widget widget-approval" data-pending={decided ? undefined : ""}>
      <header className="widget-head">
        <div className="widget-titles">
          {remote ? (
            <h4 className="ssh-approval-head">
              <span className="ssh-approval-icon">
                <ServerIcon size={15} />
              </span>
              {call.name === "run_command" ? t(remote.node ? "node.approval.title" : "ssh.approval.title") : TITLE[call.name] ? t(TITLE[call.name]) : t("approval.title.other", { tool: shown.name })}
            </h4>
          ) : (
            <h4>{TITLE[call.name] ? t(TITLE[call.name]) : t("approval.title.other", { tool: shown.name })}</h4>
          )}
          <p className="widget-sub">{remote ? t(remote.node ? "node.approval.note" : "ssh.approval.note") : approvalSubtitle(t, call.name, pending.reason)}</p>
        </div>
        <span className="spacer" />
        <span className={`pill ${decided === "approved" ? "ok" : decided ? "danger" : "warn"}`} aria-live="polite">
          {t(decided === "approved" ? "approval.approved" : decided ? "approval.denied" : "approval.pending")}
        </span>
      </header>
      <div className="widget-body">
        {preview ? <Preview p={preview} /> : <JsonView value={shown.arguments} />}
      </div>
      {ruleMode && !decided ? (
        <div className="decision approval-rule-inline">
          <div className="approval-rule-inline-row">
            <span className="approval-rule-inline-label">
              {t(ruleMode === "allow" ? "approval.rulePromptAllow" : "approval.rulePromptDeny", { tool: shown.name })}
            </span>
            <Select<ApprovalMatchType>
              className="approval-rule-select"
              value={matchType}
              disabled={savingRule}
              onChange={setMatchType}
              options={[
                { value: "prefix", label: t("approvals.match.prefix") },
                { value: "glob", label: t("approvals.match.glob") },
                { value: "exact", label: t("approvals.match.exact") },
                { value: "regex", label: t("approvals.match.regex") },
              ]}
            />
            <input
              autoFocus
              className="reason"
              value={pattern}
              disabled={savingRule}
              onChange={(e) => setPattern(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing) void saveAndAct(ruleMode);
                if (e.key === "Escape") setRuleMode(null);
              }}
            />
            <button type="button" className="btn ghost" disabled={savingRule} onClick={() => setRuleMode(null)}>
              {t("common.back")}
            </button>
            <button
              type="button"
              className={`btn ${ruleMode === "allow" ? "primary" : ""}`}
              disabled={savingRule || !pattern.trim()}
              onClick={() => void saveAndAct(ruleMode)}
            >
              {t(ruleMode === "allow" ? "approval.saveAndAllow" : "approval.saveAndDeny")}
            </button>
          </div>
          {ruleError && <div className="error-text">{ruleError}</div>}
        </div>
      ) : (
        <>
          <DecisionFooter
            disabled={!!decided}
            canApprove={preview?.kind !== "error"}
            approveLabel={remote ? t("ssh.approval.approveOn", { host: remote.host }) : undefined}
            onApprove={async () => {
              await onApprove();
              setDecided("approved");
            }}
            onDeny={async (reason) => {
              await onDeny(reason);
              setDecided("denied");
            }}
          />
          {canSaveRule && !decided && (
            <div className="approval-rule-quick">
              <button
                type="button"
                className="text-btn"
                onClick={() => {
                  setRuleError(null);
                  setRuleMode("deny");
                }}
              >
                {t("approval.alwaysDeny")}
              </button>
              <span className="spacer" />
              {!remote && (
              <button
                type="button"
                className="text-btn approval-rule-allow-btn"
                onClick={() => {
                  setRuleError(null);
                  setRuleMode("allow");
                }}
              >
                {workspaceRoot ? t("approval.allowInWorkspace") : t("approval.alwaysAllow")}
                {` ("${suggested.pattern}")`}
              </button>
              )}
            </div>
          )}
        </>
      )}
    </section>
  );
}

// ----- configure_mcp_server result -----------------------------------------------------------

interface McpConfigured {
  action?: string;
  mcp_server_id?: string;
  name?: string;
  test?: { ok: boolean; error?: string; tools?: string[] } | null;
  discovered_tools?: string[];
}

/** Completed registration: usable in this chat via call_mcp_tool; can also start a new chat that binds it directly. */
export function McpConfiguredCard({ result, onStart }: { result: ToolResult; onStart: (serverId: string) => Promise<void> }) {
  const t = useT();
  let data: McpConfigured = {};
  try {
    data = JSON.parse(result.content);
  } catch {
    return null;
  }
  // `suggest_new_session` is what results stored before live discovery (#147) say.
  if ((data.action !== "available_in_session" && data.action !== "suggest_new_session") || !data.mcp_server_id) return null;
  const live = data.action === "available_in_session";
  const tools = data.discovered_tools ?? [];
  return (
    <section className="widget mcp-done">
      <header className="widget-head">
        <h4>
          {t("mcpDone.title", { name: data.name ?? "" })}
        </h4>
        <span className="spacer" />
        {data.test ? data.test.ok ? <span className="pill ok">{t("mcpDone.ok")}</span> : <span className="pill danger">{t("mcpDone.failed")}</span> : null}
      </header>
      <div className="widget-body">
        {tools.length > 0 && (
          <div className="chips">
            {tools.map((t) => (
              <code key={t} className="chip">
                {t}
              </code>
            ))}
          </div>
        )}
        {data.test?.error && <div className="error-text">{data.test.error}</div>}
        <div className="wactions">
          <button className={live ? "btn" : "btn primary"} onClick={() => onStart(data.mcp_server_id!)}>
            {t("mcpDone.start")}
          </button>
          <span className="muted">{t(live ? "mcpDone.liveNote" : "mcpDone.note")}</span>
        </div>
      </div>
    </section>
  );
}
