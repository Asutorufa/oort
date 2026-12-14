import { useState } from "react";
import { errorText, sessions } from "../../api";
import type { LiveElicitation, ToolCall } from "../../api/types";
import { useT } from "../../i18n";
import { ElicitationCard, type Elicitation } from "./ElicitationCard";

/**
 * Questions that running MCP tools ask (`elicitation/create`). They are not part of the history:
 * the answer goes back to the tool, and the card goes away once it is resolved.
 */
export function McpQuestions({ sessionId, items }: { sessionId: string; items: LiveElicitation[] }) {
  return (
    <>
      {items.map((e) => (
        <McpQuestion key={e.request_id} sessionId={sessionId} item={e} />
      ))}
    </>
  );
}

function McpQuestion({ sessionId, item }: { sessionId: string; item: LiveElicitation }) {
  const t = useT();
  const [error, setError] = useState<string | null>(null);
  const { request } = item;
  const call: ToolCall = { id: item.request_id, name: "ask_user", arguments: { question: request.message } };
  const elicitation: Elicitation =
    request.mode === "url" ? { mode: "url", url: request.url } : { mode: "form", schema: request.schema as Elicitation["schema"] };
  const answer = async (content: string) => {
    setError(null);
    try {
      await sessions.answerElicitation(sessionId, item.request_id, JSON.parse(content));
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <div className="mcp-question" data-call={item.call_id}>
      <div className="muted mcp-question-from">{t("mcpAsk.from", { server: request.source })}</div>
      <ElicitationCard call={call} elicitation={elicitation} pending onAnswer={answer} />
      {error && <div className="warn-text">{error}</div>}
    </div>
  );
}
