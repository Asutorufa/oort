import { motion, useReducedMotion } from "motion/react";
import { useState } from "react";
import { enter, tap } from "../../../lib/motion";
import type { ApprovalPreview, PendingApproval, Preset, ToolCall, ToolResult } from "../../../api/types";
import { AlertIcon, ShieldIcon } from "../../../brand/Icons";
import { useT, type Key } from "../../../i18n";
import { ScenePage } from "../../../views/bots/ScenePage";
import { chatWith } from "../../../views/bots/chatWith";
import { DiffView } from "../../../widgets/ApprovalDiff";
import { THEMES } from "../../../theme/ThemeProvider";
import { BotAvatar } from "../../everyday/BotAvatar";
import { DecisionFooter } from "../Decision";
import { useSceneChoices } from "../scene/SceneSelect";

type BotPreview = Extract<ApprovalPreview, { kind: "bot" }>;

/** `tool:utilities` → "Tool: Web and time"; `*` lifts the cap. */
function widenedLabel(w: string, t: (k: Key, p?: Record<string, string>) => string): string {
  const [kind, value] = [w.slice(0, w.indexOf(":")), w.slice(w.indexOf(":") + 1)];
  if (kind === "tool") return value === "*" ? t("bots.card.allTools") : t("bots.card.tool", { name: t(`groups.${value}` as Key) });
  if (kind === "app") return value === "*" ? t("bots.card.allApps") : t("bots.card.app", { name: value });
  return t("bots.card.memory", { scope: t(`bots.memory.${value}` as Key) });
}

/**
 * Approval of `save_bot` (#256). Always asked for: a new bot shows its whole drafted prompt and
 * permissions, an update its prompt diff; any widened tool, app or memory access is flagged.
 */
export function SaveBotCard({ pending, preview, onApprove, onDeny }: { pending: PendingApproval; preview: BotPreview; onApprove: () => Promise<void>; onDeny: (reason: string) => Promise<void> }) {
  const t = useT();
  const [decided, setDecided] = useState<"approved" | "denied" | null>(null);
  const reduced = useReducedMotion() ?? false;
  const bot = { id: preview.bot_id, name: preview.display_name, display_name: preview.display_name, avatar_kind: preview.avatar_kind, avatar_ref: preview.avatar_ref };
  return (
    <motion.section className="pg-approval bot-approval" aria-label={t("bots.card.label")} data-pending={decided ? undefined : ""} variants={enter} initial={reduced ? false : "hidden"} animate="shown">
      <header>
        <span className="pg-approval-icon">
          <ShieldIcon size={17} />
        </span>
        <div className="pg-approval-title">
          <div>
            <b>{t(preview.exists ? "bots.card.update" : "bots.card.create", { name: preview.display_name })}</b>
            <span className="mono pg-ask">ALWAYS_ASK</span>
          </div>
          <p>{t("bots.card.frozen")}</p>
        </div>
        <span className={`au-pill mono ${decided === "denied" ? "danger" : ""}`} aria-live="polite">
          {decided ? t(decided === "approved" ? "approval.approved" : "approval.denied") : pending.call.name}
        </span>
      </header>
      <div className="bot-approval-who">
        <BotAvatar bot={bot} size={36} />
        <div>
          <b>
            {preview.old_display_name && preview.old_display_name !== preview.display_name ? `${preview.old_display_name} → ` : ""}
            {preview.display_name}
          </b>
          {preview.bio && <p>{preview.bio}</p>}
        </div>
      </div>
      {preview.widened.length > 0 && (
        <div className="bot-approval-widened" role="note">
          <AlertIcon size={14} />
          <div>
            <b>{t("bots.card.widened")}</b>
            <ul>
              {preview.widened.map((w) => (
                <li key={w}>{widenedLabel(w, t)}</li>
              ))}
            </ul>
          </div>
        </div>
      )}
      <div className="bot-approval-perms mono">
        <span>{t("bots.card.tools")}: {preview.allowed_tools ? preview.allowed_tools.join(", ") || "—" : t("bots.card.uncapped")}</span>
        <span>{t("bots.card.apps")}: {preview.allowed_mcp_servers ? preview.allowed_mcp_servers.join(", ") || "—" : t("bots.card.uncapped")}</span>
        <span>{t("bots.memory")}: {t(`bots.memory.${preview.memory_scope}` as Key)}</span>
        <LookLines preview={preview} />
        {preview.scene_removed && <span>{t("bots.ownScene.reset")}</span>}
      </div>
      {preview.scene_html && <ScenePage html={preview.scene_html} />}
      {preview.prompt_diff != null ? (
        preview.prompt_diff.trim() ? <DiffView diff={preview.prompt_diff} /> : <p className="au-muted">{t("bots.card.promptSame")}</p>
      ) : (
        <pre className="bot-approval-prompt">{preview.system_prompt || "—"}</pre>
      )}
      <footer>
        <DecisionFooter
          plain
          disabled={!!decided}
          approveLabel={t("bots.card.approve")}
          onApprove={async () => {
            await onApprove();
            setDecided("approved");
          }}
          onDeny={async (reason) => {
            await onDeny(reason);
            setDecided("denied");
          }}
        />
      </footer>
    </motion.section>
  );
}

/** The look of the bot's chats (#309), where the bot has one or loses the one it had. */
function LookLines({ preview }: { preview: BotPreview }) {
  const t = useT();
  const { accent, old_accent, chat_scene, old_chat_scene } = preview;
  const scenes = useSceneChoices(null);
  const accentName = (id: string | null) => {
    const theme = THEMES.find((x) => x.id === id);
    return theme ? t(theme.label) : (id ?? t("bots.lookDefault"));
  };
  const sceneName = (id: string | null) => (id === "own" ? t("bots.ownScene.name") : id ? (scenes.find((c) => c.id === id)?.label ?? id) : t("bots.lookDefault"));
  const line = (label: string, now: string | null, before: string | null, name: (id: string | null) => string) =>
    (now || before) && (
      <span>
        {label}: {preview.exists && now !== before ? `${name(before)} → ` : ""}
        {name(now)}
      </span>
    );
  return (
    <>
      {line(t("settings.accent"), accent, old_accent, accentName)}
      {line(t("scene.title"), chat_scene, old_chat_scene, sceneName)}
    </>
  );
}

/** After an approved `save_bot`: one click to a new chat with the bot as saved (#256). */
export function SavedBotCards({ calls, results }: { calls: ToolCall[]; results: Map<string, ToolResult> }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  return calls.flatMap((call) => {
    const result = results.get(call.id);
    if (call.name !== "save_bot" || !result || result.is_error) return [];
    let out: { saved?: string; display_name?: string };
    try {
      out = JSON.parse(result.content) as typeof out;
    } catch {
      return [];
    }
    if (!out.saved) return [];
    const bot = { id: out.saved, name: out.display_name ?? "" } as Preset;
    return [
      <motion.div key={`${call.id}:bot`} className="pg-card bot-saved" variants={enter} initial={reduced ? false : "hidden"} animate="shown">
        <span className="pg-card-title">
          <span>{t("bots.card.saved", { name: out.display_name ?? "" })}</span>
        </span>
        <motion.button type="button" className="btn small primary" whileTap={tap} onClick={() => chatWith(bot)}>
          {t("bots.card.startChat")}
        </motion.button>
      </motion.div>,
    ];
  });
}
