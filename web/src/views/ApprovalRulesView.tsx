import { AnimatePresence } from "motion/react";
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
  type LocalReviewerStatus,
} from "../api/approvalRules";
import type { Provider } from "../api/types";
import { CheckIcon, PlusIcon, XIcon } from "../brand/Icons";
import { Modal } from "../components/common";
import { HeaderActions, SettingsLoading } from "../components/settings/MasterDetail";
import { SegmentedControl, Select, Switch } from "../components/ui";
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
    allow_threshold: null,
    deny_threshold: null,
  });
  const [savingReviewer, setSavingReviewer] = useState(false);
  const [localStatus, setLocalStatus] = useState<LocalReviewerStatus | null>(null);
  const [downloadingLocal, setDownloadingLocal] = useState(false);
  const [reloadingLocal, setReloadingLocal] = useState(false);

  const loadAll = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [r, rev, provs, lstat] = await Promise.all([
        approvalRules.list(),
        approvalRules.getReviewer(),
        providers.list(),
        approvalRules.getLocalReviewerStatus().catch(() => null),
      ]);
      setRules(r);
      setReviewer(rev);
      setProviderList(provs.filter((p) => p.is_enabled));
      setLocalStatus(lstat);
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
          : ["read_file", "write_file", "edit_file", "save_attachment", "glob", "grep_files"].includes(testTool)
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
        allow_threshold: reviewer.allow_threshold ?? null,
        deny_threshold: reviewer.deny_threshold ?? null,
      });
      setReviewer(saved);
      setNotice(t("approvals.reviewerSaved"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSavingReviewer(false);
    }
  };

  const downloadDefaultModel = async () => {
    setDownloadingLocal(true);
    setError(null);
    setNotice(null);
    try {
      await approvalRules.downloadDefaultReviewer(reviewer.endpoint_url);
      const lstat = await approvalRules.getLocalReviewerStatus().catch(() => null);
      setLocalStatus(lstat);
      setNotice(t("approvals.localDownloaded"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setDownloadingLocal(false);
    }
  };

  const reloadLocalModel = async () => {
    setReloadingLocal(true);
    setError(null);
    setNotice(null);
    try {
      await approvalRules.reloadLocalReviewer(reviewer.endpoint_url);
      const lstat = await approvalRules.getLocalReviewerStatus().catch(() => null);
      setLocalStatus(lstat);
      setNotice(t("approvals.localReloaded"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setReloadingLocal(false);
    }
  };

  const visibleRules = rules.filter((r) => filter === "all" || r.scope === filter);

  return (
    <div className="approvals-page">
      <HeaderActions>
        <button type="button" className="head-action" onClick={() => void applyTemplates()}>
          {t("approvals.applyTemplates")}
        </button>
        <button
          type="button"
          className="head-action primary-action"
          onClick={() => {
            resetForm();
            setShowForm(true);
          }}
        >
          <PlusIcon size={14} />
          <span>{t("approvals.addRule")}</span>
        </button>
      </HeaderActions>

      {error && <div className="approvals-banner">{error}</div>}
      {notice && <div className="approvals-notice">{notice}</div>}

      {/* Section 1: Scope Filter + Dry-run Test Bar */}
      <div className="approvals-controls">
        <div className="approvals-controls-row">
          <SegmentedControl<"all" | "global" | "workspace">
            size="sm"
            ariaLabel={t("approvals.scope")}
            value={filter}
            onChange={setFilter}
            options={[
              { value: "all", label: `${t("approvals.filterAll")} (${rules.length})` },
              { value: "global", label: t("approvals.filterGlobal") },
              { value: "workspace", label: t("approvals.filterWorkspace") },
            ]}
          />
          <div className="approvals-test-bar">
            <div className="approvals-test-row">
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
            </div>
            <div className="approvals-test-row approvals-test-row-sub">
              <input
                className="approvals-input-ws"
                placeholder={t("approvals.workspacePlaceholder")}
                value={testWorkspace}
                onChange={(e) => setTestWorkspace(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing) void runDryTest();
                }}
              />
              <div className="approvals-test-submit">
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
            </div>
          </div>
        </div>

        {testResult && (
          <div className={`approvals-test-result is-${testResult.decision}`}>
            <div className="approvals-test-result-left">
              {testResult.decision === "allow" && <CheckIcon size={15} />}
              <strong>{t("approvals.testDecision", { decision: testResult.decision, source: testResult.source })}</strong>
              {testResult.reason && <span className="approvals-test-reason">{testResult.reason}</span>}
            </div>
          </div>
        )}
      </div>

      {/* Add/Edit Rule dialog */}
      <AnimatePresence>
      {showForm && (
        <Modal title={editingId ? t("approvals.editRule") : t("approvals.addRule")} onClose={resetForm}>
        <form
          className="approvals-form approvals-form-modal"
          onSubmit={(e) => {
            e.preventDefault();
            if (!savingRule && toolName.trim() && pattern.trim()) void saveRule();
          }}
        >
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
              type="submit"
              className="btn primary"
              disabled={savingRule || !toolName.trim() || !pattern.trim()}
            >
              {t("common.save")}
            </button>
          </div>
        </form>
        </Modal>
      )}
      </AnimatePresence>

      {/* Section 2: Rules Table (Desktop/Tablet) & Rule Cards (Mobile) */}
      {loading ? (
        <SettingsLoading />
      ) : visibleRules.length === 0 ? (
        <div className="approvals-empty">{t("approvals.noRules")}</div>
      ) : (
        <>
          <div className="approvals-table-wrap">
            <table className="approvals-table">
              <thead>
                <tr>
                  <th>{t("approvals.scope")}</th>
                  <th>{t("approvals.action")}</th>
                  <th>{t("approvals.toolName")}</th>
                  <th>{t("approvals.pattern")}</th>
                  <th>{t("approvals.note")}</th>
                  <th className="is-right">{t("approvals.edit")}</th>
                </tr>
              </thead>
              <tbody>
                {visibleRules.map((rule) => (
                  <tr key={rule.id}>
                    <td className="approvals-scope-cell">
                      {t(rule.scope === "workspace" ? "approvals.scope.workspace" : "approvals.scope.global")}
                    </td>
                    <td>
                      <span className={rule.action === "allow" ? "approvals-pill-allow" : "approvals-pill-deny"}>
                        {rule.action === "allow" ? <CheckIcon size={12} /> : <XIcon size={12} />}
                        <span>{t(rule.action === "allow" ? "approvals.action.allow" : "approvals.action.deny")}</span>
                      </span>
                    </td>
                    <td className="approvals-mono">{rule.tool_name}</td>
                    <td className="approvals-mono">
                      {rule.match_type}: {rule.pattern}
                    </td>
                    <td className="approvals-note-cell">
                      {rule.note || (rule.workspace_root ?? "—")}
                      {rule.hit_count > 0 && (
                        <span className="muted">
                          {" "}
                          · {t("approvals.hits", { count: rule.hit_count })}
                          {rule.last_used_at ? ` · ${fmt.relative(Date.parse(rule.last_used_at))}` : ""}
                        </span>
                      )}
                    </td>
                    <td className="is-right">
                      <div className="approvals-row-actions">
                        <button type="button" className="text-btn" onClick={() => startEdit(rule)}>
                          {t("approvals.edit")}
                        </button>
                        <button type="button" className="text-btn danger" onClick={() => void removeRule(rule.id)}>
                          {t("common.delete")}
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          <div className="approvals-mobile-cards">
            {visibleRules.map((rule) => (
              <div key={rule.id} className="approvals-mcard">
                <div className="approvals-mcard-top">
                  <span className={rule.action === "allow" ? "approvals-pill-allow" : "approvals-pill-deny"}>
                    {rule.action === "allow" ? <CheckIcon size={12} /> : <XIcon size={12} />}
                    <span>{t(rule.action === "allow" ? "approvals.action.allow" : "approvals.action.deny")}</span>
                  </span>
                  <div className="approvals-row-actions">
                    <button type="button" className="text-btn" onClick={() => startEdit(rule)}>
                      {t("approvals.edit")}
                    </button>
                    <button type="button" className="text-btn danger" onClick={() => void removeRule(rule.id)}>
                      {t("common.delete")}
                    </button>
                  </div>
                </div>
                <div className="approvals-mcard-pattern">
                  {rule.tool_name} · {rule.match_type}: {rule.pattern}
                </div>
                <div className="approvals-mcard-meta">
                  {t(rule.scope === "workspace" ? "approvals.scope.workspace" : "approvals.scope.global")}
                  {rule.note ? ` · ${rule.note}` : ""}
                </div>
              </div>
            ))}
          </div>
        </>
      )}

      {/* Section 3: Automated LLM Reviewer */}
      <section className="approvals-reviewer-card">
        <div className="approvals-reviewer-head">
          <div>
            <h3>{t("approvals.reviewerTitle")}</h3>
            <p>{t("approvals.reviewerDesc")}</p>
          </div>
          <Switch
            checked={reviewer.enabled}
            ariaLabel={t("approvals.reviewerEnabled")}
            onChange={(checked) =>
              setReviewer((prev) => ({
                ...prev,
                enabled: checked,
                kind: checked && prev.kind === "disabled" ? "chat_model" : prev.kind,
              }))
            }
          />
        </div>

        <div className="approvals-reviewer-grid">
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
                { value: "local_onnx", label: t("approvals.reviewerKind.local_onnx") },
                { value: "chat_model", label: t("approvals.reviewerKind.chat_model") },
                { value: "systemone", label: t("approvals.reviewerKind.systemone") },
                { value: "webhook", label: t("approvals.reviewerKind.webhook") },
              ]}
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
            <label className="approvals-span-2">
              <span>{t("approvals.reviewerEndpoint")}</span>
              <input
                placeholder={t("approvals.reviewerEndpointPlaceholder")}
                value={reviewer.endpoint_url ?? ""}
                onChange={(e) => setReviewer((prev) => ({ ...prev, endpoint_url: e.target.value || null }))}
              />
            </label>
          )}

          {reviewer.kind === "local_onnx" && (
            <>
              <label className="approvals-span-2">
                <span>{t("approvals.localModelDir")}</span>
                <input
                  placeholder={localStatus?.model_dir || t("approvals.localModelDirPlaceholder")}
                  value={reviewer.endpoint_url ?? ""}
                  onChange={(e) => setReviewer((prev) => ({ ...prev, endpoint_url: e.target.value || null }))}
                />
              </label>
              <label>
                <span>
                  {t("approvals.localAllowThreshold")} ({(reviewer.allow_threshold ?? 0.96).toFixed(2)})
                </span>
                <input
                  type="range"
                  min={0.8}
                  max={0.99}
                  step={0.01}
                  value={reviewer.allow_threshold ?? 0.96}
                  onChange={(e) =>
                    setReviewer((prev) => ({ ...prev, allow_threshold: Number(e.target.value) }))
                  }
                />
              </label>
              <label>
                <span>
                  {t("approvals.localDenyThreshold")} ({(reviewer.deny_threshold ?? 0.9).toFixed(2)})
                </span>
                <input
                  type="range"
                  min={0.7}
                  max={0.99}
                  step={0.01}
                  value={reviewer.deny_threshold ?? 0.9}
                  onChange={(e) =>
                    setReviewer((prev) => ({ ...prev, deny_threshold: Number(e.target.value) }))
                  }
                />
              </label>
            </>
          )}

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
        </div>

        {(reviewer.kind === "systemone" || reviewer.kind === "webhook") && (
          <div className="approvals-guardrails">{t("approvals.reviewerReservedNote")}</div>
        )}
        {reviewer.kind === "local_onnx" && localStatus && (
          <div className="approvals-guardrails">
            {localStatus.installed
              ? `${t("approvals.localInstalled")}: ${localStatus.manifest?.model_id ?? "model.int8.onnx"}`
              : t("approvals.localNotInstalled")}
            {!localStatus.feature_enabled ? ` · ${t("approvals.localFeatureDisabled")}` : ""}
          </div>
        )}
        <p className="approvals-guardrails">{t("approvals.reviewerGuardrails")}</p>

        <div className="approvals-form-actions">
          {reviewer.kind === "local_onnx" && (
            <>
              <button
                type="button"
                className="btn"
                disabled={downloadingLocal}
                onClick={() => void downloadDefaultModel()}
              >
                {downloadingLocal ? t("approvals.localDownloading") : t("approvals.localDownloadBtn")}
              </button>
              <button
                type="button"
                className="btn"
                disabled={reloadingLocal || !localStatus?.installed || !localStatus?.feature_enabled}
                onClick={() => void reloadLocalModel()}
              >
                {t("approvals.localReloadBtn")}
              </button>
            </>
          )}
          <button type="button" className="btn primary" disabled={savingReviewer} onClick={() => void saveReviewer()}>
            {t("common.save")}
          </button>
        </div>
      </section>
    </div>
  );
}
