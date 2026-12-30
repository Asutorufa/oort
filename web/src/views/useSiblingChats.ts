import { errorText, sessions } from "../api";
import type { CreateSessionRequest, SessionDetail } from "../api/types";
import { navigate } from "../hooks/useHashRoute";
import { useT } from "../i18n";
import { placeOfSession, sessionPlace } from "../lib/place";
import { newQuote, withQuotes } from "../lib/quote";

/** Starting another chat like the open one (same model, tools and folder; private stays private). */
export function useSiblingChats(detail: SessionDetail | null, onListChanged: () => void, setError: (message: string) => void) {
  const t = useT();
  const create = async (from: SessionDetail, more: CreateSessionRequest) => {
    try {
      const d = await sessions.create({
        provider_id: from.settings.provider_id,
        mcp_server_ids: from.settings.mcp_servers.map((b) => b.id),
        builtin_groups: from.lineage.builtin_groups,
        workspace_root: from.lineage.workspace_root ?? undefined,
        ...sessionPlace(placeOfSession(from.lineage)),
        approval_policy: from.approval_policy,
        ephemeral: from.ephemeral || undefined,
        ...more,
      });
      onListChanged();
      navigate("chat", d.id);
    } catch (e) {
      setError(errorText(e));
    }
  };
  return {
    /** Starts from what a side ask explained. */
    continueSideAsk: async (selection: string, answer: string) => {
      if (detail) await create(detail, { model: detail.model, message: withQuotes([newQuote(selection), newQuote(answer)], t("side.followUp")) });
    },
    /** With the MCP server just registered. */
    startWithMcp: async (serverId: string) => {
      if (!detail) return;
      await create(detail, {
        model: detail.settings.model,
        mcp_server_ids: [...detail.settings.mcp_servers.map((b) => b.id), serverId],
        title: detail.ephemeral ? undefined : t("chat.mcpSessionTitle", { title: detail.title || t("chat.newSessionTitle") }),
      });
    },
  };
}
