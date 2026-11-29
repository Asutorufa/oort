import type { Message } from "./en";

export const forkSearchEn = {
  "thread.editMessage": "Edit",
  "thread.editSave": "Save & fork",
  "thread.editHint": "Creates a branched chat from this message",
  "thread.forkHere": "Fork from here",
  "thread.forked": "Branched into a new chat",
} as const satisfies Record<string, Message>;

export type ForkSearchKey = keyof typeof forkSearchEn;

export const forkSearchJa: Record<ForkSearchKey, Message> = {
  "thread.editMessage": "編集",
  "thread.editSave": "保存して分岐",
  "thread.editHint": "このメッセージから新しいチャットへ分岐します",
  "thread.forkHere": "ここから分岐",
  "thread.forked": "新しいチャットに分岐しました",
};

export const forkSearchKo: Record<ForkSearchKey, Message> = {
  "thread.editMessage": "편집",
  "thread.editSave": "저장 후 분기",
  "thread.editHint": "이 메시지부터 새 채팅으로 분기합니다",
  "thread.forkHere": "여기서 분기",
  "thread.forked": "새 채팅으로 분기했습니다",
};
