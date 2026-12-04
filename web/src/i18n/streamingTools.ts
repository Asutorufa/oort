export const streamingToolsEn = {
  "thread.liveOutput": "Live output",
  "thread.showFullOutput": "Show full output",
  "thread.fullOutputClipped": "Showing the first {{shown}} characters",
  "cmd.exit": "exit {{code}}",
  "cmd.timedOut": "timed out",
  "cmd.noOutput": "No output",
  "cmd.raw": "Raw",
  "cmd.formatted": "Formatted",
  "cmd.background": "Background",
  "cmd.awaiting": "Awaiting approval",
  "tl.steps": { one: "{{count}} step", other: "{{count}} steps" },
} as const;

export type StreamingToolsKey = keyof typeof streamingToolsEn;

export const streamingToolsJa: Record<StreamingToolsKey, string> = {
  "thread.liveOutput": "ライブ出力",
  "thread.showFullOutput": "出力全体を表示",
  "thread.fullOutputClipped": "先頭の {{shown}} 文字を表示しています",
  "cmd.exit": "exit {{code}}",
  "cmd.timedOut": "タイムアウト",
  "cmd.noOutput": "出力なし",
  "cmd.raw": "Raw",
  "cmd.formatted": "整形表示",
  "cmd.background": "バックグラウンド",
  "cmd.awaiting": "承認待ち",
  "tl.steps": "{{count}} ステップ",
};

export const streamingToolsKo: Record<StreamingToolsKey, string> = {
  "thread.liveOutput": "실시간 출력",
  "thread.showFullOutput": "전체 출력 보기",
  "thread.fullOutputClipped": "처음 {{shown}}자를 표시합니다",
  "cmd.exit": "exit {{code}}",
  "cmd.timedOut": "시간 초과",
  "cmd.noOutput": "출력 없음",
  "cmd.raw": "Raw",
  "cmd.formatted": "서식 보기",
  "cmd.background": "백그라운드",
  "cmd.awaiting": "승인 대기",
  "tl.steps": "{{count}}단계",
};
