import { chatSide, type Chat } from "../lib/pager";
import { usePaneSlide } from "./usePaneSlide";

const keyOf = (c: Chat) => `${c.isPrivate}:${c.id}`;

/** The whole card slides, with what is open beside the conversation. */
const pane = () => document.querySelector<HTMLElement>(".chat-pane");

/** Where a chat's row stands in the sidebar, when it is drawn. */
function rowTop(id: string): number | null {
  const row = document.querySelector(`.conversations [data-session="${CSS.escape(id)}"]`);
  return row && row.getClientRects().length > 0 ? row.getBoundingClientRect().top : null;
}

/** The chat to draw while `wanted` is open: it slides in from the side its row lies on. */
export const useChatSlide = (wanted: Chat, order: readonly string[], instant: boolean): Chat =>
  usePaneSlide(wanted, keyOf, (from, to) => (instant ? null : { pane, side: () => chatSide(from, to, order, rowTop) }));
