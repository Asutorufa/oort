import type { Message } from "./en";

export const widgetsEn = {
  "widget.interactions": { one: "{{count}} action", other: "{{count}} actions" },
  "widget.selectedCount": "{{count}} selected",
  "widget.clearSelection": "Clear",
  "widget.selectAll": "Select all visible rows",
  "widget.selectRow": "Select row {{row}}",
  "widget.expandDetail": "Show details",
  "widget.collapseDetail": "Hide details",
  "widget.jumpToReply": "Jump to reply",
  "widget.waitingTurn": "Waiting for reply…",
  "widget.editResubmit": "Edit & resubmit",
  "widget.resubmit": "Resubmit",
  "widget.submittedCount": "Sent (×{{count}})",
  "widget.batchAction": "{{action}} ({{count}})",
  "thread.tableChoseDetail": "“{{action}}” · {{summary}}",
  "thread.tableChoseBatch": "“{{action}}” ({{count}} rows)",
} as const satisfies Record<string, Message>;

export type WidgetsKey = keyof typeof widgetsEn;

export const widgetsJa: Record<WidgetsKey, Message> = {
  "widget.interactions": { other: "{{count}} 件の操作" },
  "widget.selectedCount": "{{count}} 件選択中",
  "widget.clearSelection": "解除",
  "widget.selectAll": "表示中の行をすべて選択",
  "widget.selectRow": "{{row}} 行目を選択",
  "widget.expandDetail": "詳細を表示",
  "widget.collapseDetail": "詳細を隠す",
  "widget.jumpToReply": "返信へ移動",
  "widget.waitingTurn": "応答を待っています…",
  "widget.editResubmit": "編集して再送信",
  "widget.resubmit": "再送信",
  "widget.submittedCount": "送信済み (×{{count}})",
  "widget.batchAction": "{{action}} ({{count}})",
  "thread.tableChoseDetail": "「{{action}}」 · {{summary}}",
  "thread.tableChoseBatch": "「{{action}}」 ({{count}} 件)",
};

export const widgetsKo: Record<WidgetsKey, Message> = {
  "widget.interactions": { other: "{{count}}회 작업" },
  "widget.selectedCount": "{{count}}개 선택됨",
  "widget.clearSelection": "해제",
  "widget.selectAll": "표시된 모든 행 선택",
  "widget.selectRow": "{{row}}행 선택",
  "widget.expandDetail": "세부 정보 보기",
  "widget.collapseDetail": "세부 정보 숨기기",
  "widget.jumpToReply": "답변으로 이동",
  "widget.waitingTurn": "응답을 기다리는 중…",
  "widget.editResubmit": "수정 후 다시 보내기",
  "widget.resubmit": "다시 보내기",
  "widget.submittedCount": "보냄 (×{{count}})",
  "widget.batchAction": "{{action}} ({{count}})",
  "thread.tableChoseDetail": "“{{action}}” · {{summary}}",
  "thread.tableChoseBatch": "“{{action}}” ({{count}}행)",
};
