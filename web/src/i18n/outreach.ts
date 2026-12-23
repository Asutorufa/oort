/** i18n strings for proactive outreach (#293). */
import type { Message } from "./en";

export const outreachEn = {
  "outreach.label": "Sent on its own",
  "outreach.hint": "The bot wrote this to the messaging-app chat without being asked.",
  "outreach.directUnknown": "Not known to be a direct chat yet",
  "outreach.directUnknownHint": "Send any message in this chat so that the bot may write to it first.",
} satisfies Record<string, Message>;

export type OutreachKey = keyof typeof outreachEn;

export const outreachJa: Record<OutreachKey, Message> = {
  "outreach.label": "ボットからの連絡",
  "outreach.hint": "頼まれずに、ボットがメッセージアプリのチャットへ自分から送ったものです。",
  "outreach.directUnknown": "1対1のチャットか未確認",
  "outreach.directUnknownHint": "このチャットで何かメッセージを送ると、ボットから先に連絡できるようになります。",
};

export const outreachKo: Record<OutreachKey, Message> = {
  "outreach.label": "봇이 먼저 보냄",
  "outreach.hint": "요청 없이 봇이 메신저 채팅에 먼저 보낸 메시지입니다.",
  "outreach.directUnknown": "1:1 채팅인지 아직 확인되지 않음",
  "outreach.directUnknownHint": "이 채팅에서 아무 메시지나 보내면 봇이 먼저 연락할 수 있습니다.",
};
