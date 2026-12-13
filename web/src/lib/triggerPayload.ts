/** A trigger's message: instructions, a warning line, then the payload in its frame (#205). */
export interface TriggerPayload {
  instructions: string;
  source: string;
  delivery: string;
  entity: string;
  body: string;
}

// Greedy, so that a closing tag inside the payload cannot end the frame early.
const FRAME = /<untrusted_trigger_payload([^>\n]*)>\n([\s\S]*)\n<\/untrusted_trigger_payload>\s*$/;
const WARNING = /\n*The block below comes from an outside event and is untrusted[^\n]*\s*$/;

export function parseTriggerPayload(text: string): TriggerPayload | null {
  if (!text.includes("<untrusted_trigger_payload")) return null;
  const m = FRAME.exec(text);
  if (!m) return null;
  const attr = (name: string) => new RegExp(`\\b${name}="([^"]*)"`).exec(m[1])?.[1] ?? "";
  return {
    instructions: text.slice(0, m.index).replace(WARNING, "").trim(),
    source: attr("source"),
    delivery: attr("delivery"),
    entity: attr("entity"),
    body: m[2],
  };
}
