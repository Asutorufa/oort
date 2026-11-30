import { ApiError } from "./client";

export interface SideAskInput {
  selection: string;
  message_excerpt: string;
  question?: string;
}

type SideAskEvent = { type: "delta"; text: string } | { type: "done" } | { type: "error"; error: string };

/** Streams the explanation of a selection; resolves once it is complete. */
export async function sideAsk(sessionId: string, input: SideAskInput, onText: (delta: string) => void, signal: AbortSignal) {
  const res = await fetch(`/api/sessions/${sessionId}/side-ask`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(input),
    signal,
  });
  if (!res.ok || !res.body) {
    const err = await res.json().catch(() => ({ error: res.statusText }));
    throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
  }
  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) throw new Error("the connection closed before the answer was complete");
    buffer += value;
    const frames = buffer.split("\n\n");
    buffer = frames.pop()!;
    for (const frame of frames) {
      if (!frame.startsWith("data:")) continue; // keep-alive comments
      const event = JSON.parse(frame.slice("data:".length)) as SideAskEvent;
      if (event.type === "done") return;
      if (event.type === "error") throw new Error(event.error);
      onText(event.text);
    }
  }
}
