import { useState } from "react";
import { errorText, skills } from "../api";
import type { McpSkillView } from "../api/types";
import { Markdown } from "../components/chat/LazyMarkdown";
import { useResource } from "../hooks/useResource";
import { useT, type Key } from "../i18n";
import { RefreshIcon } from "../brand/Icons";

const STATUS: Record<McpSkillView["status"], Key> = {
  approved: "mcpSkills.status.approved",
  pending: "mcpSkills.status.pending",
  changed: "mcpSkills.status.changed",
  dynamic: "mcpSkills.status.dynamic",
  invalid: "mcpSkills.status.invalid",
};

const keyOf = (s: McpSkillView) => `${s.server_id} ${s.uri}`;

/**
 * Skills offered by MCP servers (the skills extension). Each must be reviewed and approved before
 * sessions get it; an approval covers the exact files reviewed. `onChanged` reloads the skill list.
 */
export function McpSkillsPanel({ onChanged }: { onChanged: () => void }) {
  const t = useT();
  const list = useResource(() => skills.mcp(false));
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState<{ key: string; text: string; fingerprint: string } | null>(null);
  const items = list.data?.skills ?? [];

  const run = async (key: string, f: () => Promise<unknown>) => {
    setBusy(key);
    setError(null);
    try {
      await f();
      await list.reload();
      onChanged();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };
  const refresh = () =>
    run("refresh", async () => {
      const r = await skills.mcp(true);
      if (r.errors?.length) setError(r.errors.join("\n"));
    });
  const review = (s: McpSkillView) =>
    run(keyOf(s), async () => {
      const p = await skills.mcpPreview(s.server_id, s.uri);
      setPreview({ key: keyOf(s), text: p.text, fingerprint: p.fingerprint });
    });
  const approve = (s: McpSkillView, fingerprint: string) =>
    run(keyOf(s), async () => {
      await skills.approveMcp(s.server_id, s.uri, fingerprint);
      setPreview(null);
    });
  const revoke = (s: McpSkillView) => run(keyOf(s), () => skills.revokeMcp(s.server_id, s.uri));

  return (
    <details className="mcp-skills" open={items.some((s) => s.status !== "approved")}>
      <summary>
        {t("mcpSkills.title")}
        {items.length > 0 && <span className="muted"> · {items.length}</span>}
      </summary>
      <div className="row">
        <span className="muted small">{t("mcpSkills.hint")}</span>
      </div>
      <button type="button" className="text-btn" disabled={busy === "refresh"} onClick={() => void refresh()}>
        <RefreshIcon size={13} /> {t("mcpSkills.refresh")}
      </button>
      {error && <div className="warn-text">{error}</div>}
      {items.length === 0 && <div className="md-none">{t("mcpSkills.none")}</div>}
      <ul className="md-list">
        {items.map((s) => {
          const key = keyOf(s);
          const open = preview?.key === key;
          return (
            <li key={key} className="mcp-skill">
              <div className="row">
                <strong>{s.skill_name ? `/${s.skill_name}` : s.name}</strong>
                <span className="spacer" />
                <span className={`pill ${s.status === "approved" ? "ok" : s.status === "pending" ? "" : "warn"}`}>{t(STATUS[s.status])}</span>
              </div>
              <div className="muted small">
                {s.server} · {s.description}
              </div>
              {s.error && <div className="warn-text">{s.error}</div>}
              <div className="wactions">
                {s.status === "approved" ? (
                  <button className="btn" disabled={busy === key} onClick={() => void revoke(s)}>
                    {t("mcpSkills.revoke")}
                  </button>
                ) : s.status !== "dynamic" ? (
                  <button className="btn" disabled={busy === key} onClick={() => (open ? setPreview(null) : void review(s))}>
                    {t(open ? "mcpSkills.hide" : "mcpSkills.review")}
                  </button>
                ) : null}
                {open && preview && (
                  <button className="btn primary" disabled={busy === key} onClick={() => void approve(s, preview.fingerprint)}>
                    {t("mcpSkills.approve")}
                  </button>
                )}
              </div>
              {open && preview && (
                <div className="skill-preview">
                  <Markdown text={preview.text} />
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </details>
  );
}
