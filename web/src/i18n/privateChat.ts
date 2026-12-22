import type { Message } from "./en";

/** Private chats (#278). */
export const privateChatEn = {
  "private.new": "Private chat",
  "private.newHint": "Private chat: nothing is saved",
  "private.title": "Private chat",
  "private.welcome": "This conversation is not saved. It is erased 3 minutes after you leave it or 12 hours after its last activity. Memories can be read but not added. Usage is still counted.",
  "private.bar": "History is not saved",
  "private.barDetail": "Memory is read-only · erased 3 min after you leave or after 12 h idle · usage is still counted",
  "private.end": "End & clear",
  "private.endConfirm": "Erase now?",
  "private.endHint": "Erase this conversation now",
  "private.erased": "The private chat was erased",
  "private.usage": "Private chats",
  "private.badge": "Private",
  "private.usageTools": { one: "{{count}} tool call", other: "{{count}} tool calls" },
} as const satisfies Record<string, Message>;

export type PrivateChatKey = keyof typeof privateChatEn;

export const privateChatJa: Record<PrivateChatKey, Message> = {
  "private.new": "プライベートチャット",
  "private.newHint": "プライベートチャット: 履歴を保存しません",
  "private.title": "プライベートチャット",
  "private.welcome": "この会話は保存されません。離れてから3分後、または最後の操作から12時間後に消去されます。メモリは参照のみで、追加はされません。使用量は記録されます。",
  "private.bar": "履歴は保存されません",
  "private.barDetail": "メモリは参照のみ · 離れて3分後、または12時間操作がないと消去 · 使用量は記録されます",
  "private.end": "終了して消去",
  "private.endConfirm": "今すぐ消去しますか？",
  "private.endHint": "この会話を今すぐ消去します",
  "private.erased": "プライベートチャットを消去しました",
  "private.usage": "プライベートチャット",
  "private.badge": "プライベート",
  "private.usageTools": { other: "ツール呼び出し {{count}} 回" },
};

export const privateChatKo: Record<PrivateChatKey, Message> = {
  "private.new": "비공개 채팅",
  "private.newHint": "비공개 채팅: 기록을 저장하지 않습니다",
  "private.title": "비공개 채팅",
  "private.welcome": "이 대화는 저장되지 않습니다. 나간 뒤 3분 또는 마지막 활동 후 12시간이 지나면 삭제됩니다. 메모리는 읽기만 하고 추가하지 않습니다. 사용량은 계속 집계됩니다.",
  "private.bar": "기록이 저장되지 않습니다",
  "private.barDetail": "메모리는 읽기 전용 · 나간 뒤 3분 또는 12시간 동안 활동이 없으면 삭제 · 사용량은 집계됩니다",
  "private.end": "종료 및 삭제",
  "private.endConfirm": "지금 삭제할까요?",
  "private.endHint": "이 대화를 지금 삭제합니다",
  "private.erased": "비공개 채팅을 삭제했습니다",
  "private.usage": "비공개 채팅",
  "private.badge": "비공개",
  "private.usageTools": { other: "도구 호출 {{count}}회" },
};
