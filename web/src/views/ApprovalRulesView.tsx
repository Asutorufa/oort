import { useCallback, useEffect, useState } from "react";
import { errorText, providers } from "../api";
import {
  approvalRules,
  type ApprovalMatchType,
  type ApprovalReviewerKind,
  type ApprovalReviewerSettings,
  type ApprovalRule,
  type ApprovalRuleAction,
  type CreateApprovalRuleInput,
  type EvaluateApprovalResponse,
} from "../api/approvalRules";
import type { Provider } from "../api/types";
import { Select } from "../components/ui";
import { useI18n } from "../i18n";

const STARTER_TEMPLATES: CreateApprovalRuleInput[] = [
  { scope: "global", tool_name: "run_command", match_type: "prefix", pattern: "cargo test", action: "allow", note: "Run Rust tests" },
  { scope: "global", tool_name: "run_command", match_type: "prefix", pattern: "git status", action: "allow", note: "Read-only git status" },
  { scope: "global", tool_name: "run_command", match_type: "prefix", pattern: "git diff", action: "allow", note: "Read-only git diff" },
  { scope: "global", tool_name: "run_command", match_type: "prefix", pattern: "rg", action: "allow", note: "Ripgrep search" },
  { scope: "global", tool_name: "run_command", match_type: "prefix", pattern: "rm -rf", action: "deny", note: "Block recursive force delete" },
  { scope: "global", tool_name: "*", match_type: "glob", pattern: "**/.env*", action: "deny", note: "Protect .env secrets" },
];

export function ApprovalRulesView() {
  const { t, fmt } = useI18n();
  const [rules, setRules] = useState<ApprovalRule[]>([]);
  const [filter, setFilter] = useState<"all" | "global" | "workspace">("all");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // Rule editor form
  const [editingId, setEditingId] = useState<string | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [scope, setScope] = useState<"global" | "workspace">("global");
  const [workspaceRoot, setWorkspaceRoot] = useState("");
  const [toolName, setToolName] = useState("run_command");
  const [matchType, setMatchType] = useState<ApprovalMatchType>("prefix");
  const [pattern, setPattern] = useState("");
  const [action, setAction] = useState<ApprovalRuleAction>("allow");
  const [note, setNote] = useState("");
  const [savingRule, setSavingRule] = useState(false);

  // Dry-run test bar
  const [testTool, setTestTool] = useState("run_command");
  const [testArg, setTestArg] = useState("");
  const [testWorkspace, setTestWorkspace] = useState("");
  const [testIncludeReviewer, setTestIncludeReviewer] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<EvaluateApprovalResponse | null>(null);

  // Reviewer settings
  const [providerList, setProviderList] = useState<Provider[]>([]);
  const [reviewer, setReviewer] = useState<ApprovalReviewerSettings>({
    enabled: false,
    kind: "disabled",
    provider_id: null,
    model: null,
    endpoint_url: null,
    max_arg_bytes: 4096,
  });
  const [savingReviewer, setSavingReviewer] = useState(false);

  const loadAll = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [r, rev, provs] = await Promise.all([
        approvalRules.list(),
        approvalRules.getReviewer(),
        providers.list(),
      ]);
      setRules(r);
      setReviewer(rev);
      setProviderList(provs.filter((p) => p.is_enabled));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const resetForm = () => {
    setEditingId(null);
    setScope("global");
    setWorkspaceRoot("");
    setToolName("run_command");
    setMatchType("prefix");
    setPattern("");
    setAction("allow");
    setNote("");
    setShowForm(false);
  };

  const startEdit = (rule: ApprovalRule) => {
    setEditingId(rule.id);
    setScope(rule.scope === "workspace" ? "workspace" : "global");
    setWorkspaceRoot(rule.workspace_root ?? "");
    setToolName(rule.tool_name);
    setMatchType(rule.match_type);
    setPattern(rule.pattern);
    setAction(rule.action);
    setNote(rule.note ?? "");
    setShowForm(true);
  };

  const saveRule = async () => {
    setSavingRule(true);
    setError(null);
    setNotice(null);
    try {
      if (editingId) {
        await approvalRules.update(editingId, {
          scope,
          workspace_root: scope === "workspace" ? workspaceRoot.trim() : null,
          tool_name: toolName.trim(),
          match_type: matchType,
          pattern: pattern.trim(),
          action,
          note: note.trim() || null,
        });
      } else {
        await approvalRules.create({
          scope,
          workspace_root: scope === "workspace" ? workspaceRoot.trim() : undefined,
          tool_name: toolName.trim(),
          match_type: matchType,
          pattern: pattern.trim(),
          action,
          note: note.trim() || undefined,
        });
      }
      resetForm();
      setNotice(t("approval.ruleSaved"));
      await loadAll();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSavingRule(false);
    }
  };

  const removeRule = async (id: string) => {
    setError(null);
    try {
      await approvalRules.remove(id);
      setRules((prev) => prev.filter((r) => r.id !== id));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const applyTemplates = async () => {
    setError(null);
    setNotice(null);
    const existingKeys = new Set(rules.map((r) => `${r.scope}|${r.tool_name}|${r.match_type}|${r.pattern}|${r.action}`));
    let added = 0;
    try {
      for (const tpl of STARTER_TEMPLATES) {
        const key = `${tpl.scope}|${tpl.tool_name}|${tpl.match_type}|${tpl.pattern}|${tpl.action}`;
        if (!existingKeys.has(key)) {
          await approvalRules.create(tpl);
          added++;
        }
      }
      setNotice(t("approvals.templatesAdded", { count: added }));
      await loadAll();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const runDryTest = async () => {
    setTesting(true);
    setError(null);
    try {
      const args =
        testTool === "run_command"
          ? { command: testArg }
          : ["read_file", "write_file", "edit_file", "glob", "grep_files"].includes(testTool)
            ? { path: testArg }
            : (() => {
                try {
                  return JSON.parse(testArg || "{}");
                } catch {
                  return { input: testArg };
                }
              })();
      const res = await approvalRules.evaluate({
        tool_name: testTool,
        args,
        workspace_root: testWorkspace.trim() || undefined,
        include_reviewer: testIncludeReviewer,
      });
      setTestResult(res);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setTesting(false);
    }
  };

  const saveReviewer = async () => {
    setSavingReviewer(true);
    setError(null);
    setNotice(null);
    try {
      const saved = await approvalRules.saveReviewer({
        enabled: reviewer.enabled && reviewer.kind !== "disabled",
        kind: reviewer.kind,
        provider_id: reviewer.provider_id || null,
        model: reviewer.model || null,
        endpoint_url: reviewer.endpoint_url || null,
        max_arg_bytes: Number(reviewer.max_arg_bytes) || 4096,
      });
      setReviewer(saved);
      setNotice(t("approvals.reviewerSaved"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSavingReviewer(false);
    }
  };

  const visibleRules = rules.filter((r) => filter === "all" || r.scope === filter);

  return (
    <div className="approvals-page">
      {error && <div className="error-text approvals-banner">{error}</div>}
      {notice && <div className="approvals-notice">{notice}</div>}

      {/* Section 1: Test Command Bar */}
      <section className="approvals-card">
        <div className="approvals-card-head">
          <div>
            <h3>{t("approvals.testTitle")}</h3>
            <p className="muted">{t("approvals.testDesc")}</p>
          </div>
        </div>
        <div className="approvals-test-bar">
          <Select
            value={testTool}
            onChange={setTestTool}
            options={[
              { value: "run_command", label: "run_command" },
              { value: "write_file", label: "write_file" },
              { value: "edit_file", label: "edit_file" },
              { value: "read_file", label: "read_file" },
            ]}
          />
          <input
            className="approvals-input-grow"
            placeholder={t("approvals.testArgPlaceholder")}
            value={testArg}
            onChange={(e) => setTestArg(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) void runDryTest();
            }}
          />
          <input
            className="approvals-input-ws"
            placeholder={t("approvals.workspacePlaceholder")}
            value={testWorkspace}
            onChange={(e) => setTestWorkspace(e.target.value)}
          />
          <label className="approvals-check">
            <input
              type="checkbox"
              checked={testIncludeReviewer}
              onChange={(e) => setTestIncludeReviewer(e.target.checked)}
            />
            <span>{t("approvals.testIncludeReviewer")}</span>
          </label>
          <button type="button" className="btn primary" disabled={testing} onClick={() => void runDryTest()}>
            {t("approvals.testRun")}
          </button>
        </div>
        {testResult && (
          <div className={`approvals-test-result is-${testResult.decision}`}>
            <span className={`pill ${testResult.decision === "allow" ? "ok" : testResult.decision === "deny" ? "danger" : "warn"}`}>
              {t("approvals.testDecision", { decision: testResult.decision, source: testResult.source })}
            </span>
            {testResult.reason && <span className="approvals-test-reason">{testResult.reason}</span>}
          </div>
        )}
      </section>

      {/* Section 2: Deterministic Rules */}
      <section className="approvals-card">
        <div className="approvals-card-head">
          <div>
            <h3>{t("approvals.rulesTitle")}</h3>
            <p className="muted">{t("approvals.rulesDesc")}</p>
          </div>
          <div className="approvals-head-actions">
            <button type="button" className="btn ghost" onClick={() => void applyTemplates()}>
              {t("approvals.applyTemplates")}
            </button>
            <button
              type="button"
              className="btn primary"
              onClick={() => {
                if (showForm && !editingId) resetForm();
                else {
                  resetForm();
                  setShowForm(true);
                }
              }}
            >
              {t("approvals.addRule")}
            </button>
          </div>
        </div>

        <div className="approvals-filters">
          {(["all", "global", "workspace"] as const).map((f) => (
            <button
              key={f}
              type="button"
              className={`btn ghost ${filter === f ? "active" : ""}`}
              onClick={() => setFilter(f)}
            >
              {t(f === "all" ? "approvals.filterAll" : f === "global" ? "approvals.filterGlobal" : "approvals.filterWorkspace")}
            </button>
          ))}
        </div>

        {showForm && (
          <div className="approvals-form">
            <div className="approvals-form-grid">
              <label>
                <span>{t("approvals.scope")}</span>
                <Select<"global" | "workspace">
                  value={scope}
                  onChange={setScope}
                  options={[
                    { value: "global", label: t("approvals.scope.global") },
                    { value: "workspace", label: t("approvals.scope.workspace") },
                  ]}
                />
              </label>
              {scope === "workspace" && (
                <label>
                  <span>{t("approvals.workspaceRoot")}</span>
                  <input
                    placeholder={t("approvals.workspacePlaceholder")}
                    value={workspaceRoot}
                    onChange={(e) => setWorkspaceRoot(e.target.value)}
                  />
                </label>
              )}
              <label>
                <span>{t("approvals.action")}</span>
                <Select<ApprovalRuleAction>
                  value={action}
                  onChange={setAction}
                  options={[
                    { value: "allow", label: t("approvals.action.allow") },
                    { value: "deny", label: t("approvals.action.deny") },
                  ]}
                />
              </label>
              <label>
                <span>{t("approvals.toolName")}</span>
                <input
                  placeholder={t("approvals.toolPlaceholder")}
                  value={toolName}
                  onChange={(e) => setToolName(e.target.value)}
                />
              </label>
              <label>
                <span>{t("approvals.matchType")}</span>
                <Select<ApprovalMatchType>
                  value={matchType}
                  onChange={setMatchType}
                  options={[
                    { value: "prefix", label: t("approvals.match.prefix") },
                    { value: "glob", label: t("approvals.match.glob") },
                    { value: "regex", label: t("approvals.match.regex") },
                    { value: "exact", label: t("approvals.match.exact") },
                  ]}
                />
              </label>
              <label className="approvals-span-2">
                <span>{t("approvals.pattern")}</span>
                <input
                  placeholder={t("approvals.patternPlaceholder")}
                  value={pattern}
                  onChange={(e) => setPattern(e.target.value)}
                />
              </label>
              <label className="approvals-span-2">
                <span>{t("approvals.note")}</span>
                <input
                  placeholder={t("approvals.notePlaceholder")}
                  value={note}
                  onChange={(e) => setNote(e.target.value)}
                />
              </label>
            </div>
            <div className="approvals-form-actions">
              <button type="button" className="btn ghost" onClick={resetForm}>
                {t("common.cancel")}
              </button>
              <button
                type="button"
                className="btn primary"
                disabled={savingRule || !toolName.trim() || !pattern.trim()}
                onClick={() => void saveRule()}
              >
                {t("common.save")}
              </button>
            </div>
          </div>
        )}

        {loading ? (
          <div className="muted approvals-empty">…</div>
        ) : visibleRules.length === 0 ? (
          <div className="muted approvals-empty">{t("approvals.noRules")}</div>
        ) : (
          <ul className="approvals-list">
            {visibleRules.map((rule) => (
              <li key={rule.id} className="approvals-row">
                <div className="approvals-row-main">
                  <span className={`pill ${rule.action === "allow" ? "ok" : "danger"}`}>
                    {t(rule.action === "allow" ? "approvals.action.allow" : "approvals.action.deny")}
                  </span>
                  <span className="pill">{t(rule.scope === "workspace" ? "approvals.scope.workspace" : "approvals.scope.global")}</span>
                  <code className="approvals-code">{rule.tool_name}</code>
                  <span className="muted">{rule.match_type}:</span>
                  <code className="approvals-code approvals-pattern">{rule.pattern}</code>
                </div>
                <div className="approvals-row-meta">
                  {rule.workspace_root && <span className="muted">{rule.workspace_root}</span>}
                  {rule.note && <span className="muted">· {rule.note}</span>}
                  <span className="muted">· {t("approvals.hits", { count: rule.hit_count })}</span>
                  <span className="muted">
                    ·{" "}
                    {rule.last_used_at
                      ? t("approvals.lastUsed", { time: fmt.relative(Date.parse(rule.last_used_at)) })
                      : t("approvals.neverUsed")}
                  </span>
                </div>
                <div className="approvals-row-actions">
                  <button type="button" className="text-btn" onClick={() => startEdit(rule)}>
                    {t("approvals.edit")}
                  </button>
                  <button type="button" className="text-btn danger" onClick={() => void removeRule(rule.id)}>
                    {t("common.delete")}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* Section 3: Optional ToolApprovalReviewer */}
      <section className="approvals-card">
        <div className="approvals-card-head">
          <div>
            <h3>{t("approvals.reviewerTitle")}</h3>
            <p className="muted">{t("approvals.reviewerDesc")}</p>
          </div>
        </div>

        <div className="approvals-form-grid">
          <label className="approvals-check approvals-span-2">
            <input
              type="checkbox"
              checked={reviewer.enabled}
              onChange={(e) =>
                setReviewer((prev) => ({
                  ...prev,
                  enabled: e.target.checked,
                  kind: e.target.checked && prev.kind === "disabled" ? "chat_model" : prev.kind,
                }))
              }
            />
            <span>{t("approvals.reviewerEnabled")}</span>
          </label>

          <label>
            <span>{t("approvals.reviewerKind")}</span>
            <Select<ApprovalReviewerKind>
              value={reviewer.kind}
              onChange={(kind) =>
                setReviewer((prev) => ({
                  ...prev,
                  kind,
                  enabled: kind === "disabled" ? false : prev.enabled,
                }))
              }
              options={[
                { value: "disabled", label: t("approvals.reviewerKind.disabled") },
                { value: "chat_model", label: t("approvals.reviewerKind.chat_model") },
                { value: "systemone", label: t("approvals.reviewerKind.systemone") },
                { value: "webhook", label: t("approvals.reviewerKind.webhook") },
              ]}
            />
          </label>

          <label>
            <span>{t("approvals.reviewerMaxBytes")}</span>
            <input
              type="number"
              min={256}
              max={65536}
              value={reviewer.max_arg_bytes}
              onChange={(e) => setReviewer((prev) => ({ ...prev, max_arg_bytes: Number(e.target.value) || 4096 }))}
            />
          </label>

          {reviewer.kind === "chat_model" && (
            <>
              <label>
                <span>{t("approvals.reviewerProvider")}</span>
                <Select
                  value={reviewer.provider_id ?? ""}
                  onChange={(v) => setReviewer((prev) => ({ ...prev, provider_id: v || null }))}
                  options={[
                    { value: "", label: t("approvals.reviewerProviderNone") },
                    ...providerList.map((p) => ({
                      value: p.id,
                      label: `${p.name} (${p.default_model})`,
                    })),
                  ]}
                />
              </label>
              <label>
                <span>{t("approvals.reviewerModel")}</span>
                <input
                  placeholder={reviewer.provider_id ? t("approvals.reviewerModelPlaceholder") : t("approvals.reviewerModelSameAsChat")}
                  value={reviewer.model ?? ""}
                  onChange={(e) => setReviewer((prev) => ({ ...prev, model: e.target.value || null }))}
                />
              </label>
            </>
          )}

          {(reviewer.kind === "systemone" || reviewer.kind === "webhook") && (
            <>
              <label className="approvals-span-2">
                <span>{t("approvals.reviewerEndpoint")}</span>
                <input
                  placeholder={t("approvals.reviewerEndpointPlaceholder")}
                  value={reviewer.endpoint_url ?? ""}
                  onChange={(e) => setReviewer((prev) => ({ ...prev, endpoint_url: e.target.value || null }))}
                />
              </label>
              <div className="muted approvals-span-2 approvals-guardrails">{t("approvals.reviewerReservedNote")}</div>
            </>
          )}
        </div>

        <p className="muted approvals-guardrails">{t("approvals.reviewerGuardrails")}</p>

        <div className="approvals-form-actions">
          <button type="button" className="btn primary" disabled={savingReviewer} onClick={() => void saveReviewer()}>
            {t("common.save")}
          </button>
        </div>
      </section>
    </div>
  );
}
