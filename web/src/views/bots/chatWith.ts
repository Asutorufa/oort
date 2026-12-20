import type { Preset } from "../../api/types";
import { navigate } from "../../hooks/useHashRoute";
import { DESIGN_BOT, skipAutoBotOnce, START_WITH_BOT } from "../../lib/bots";
import { loadChatDefaults, updateChatDefaults } from "../../lib/chatDefaults";
import { NEW_DRAFT, updateDraft } from "../../lib/drafts";

/** Starts a new conversation with the bot (the new-chat screen picks it up). */
export function chatWith(bot: Pick<Preset, "id">) {
  updateChatDefaults({ presetId: bot.id });
  window.dispatchEvent(new CustomEvent(START_WITH_BOT, { detail: bot.id }));
  navigate("chat", "new");
}

/**
 * Opens a new chat, without a bot, that can author one (#256): `self_config` brings `save_bot`,
 * and the composer starts with `draft` so the person only has to send it.
 */
export function designBotInChat(draft: string) {
  const groups = loadChatDefaults().groups;
  updateChatDefaults({ presetId: null, groups: groups.includes("self_config") ? groups : [...groups, "self_config"] });
  updateDraft(NEW_DRAFT, () => ({ text: draft }));
  skipAutoBotOnce();
  window.dispatchEvent(new CustomEvent(DESIGN_BOT));
  navigate("chat", "new");
}
