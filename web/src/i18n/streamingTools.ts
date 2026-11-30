export const streamingToolsEn = {
  "thread.liveOutput": "Live output",
  "thread.showFullOutput": "Show full output",
  "thread.fullOutputClipped": "Showing the first {{shown}} characters",
} as const;

export type StreamingToolsKey = keyof typeof streamingToolsEn;

export const streamingToolsJa: Record<StreamingToolsKey, string> = {
  "thread.liveOutput": "ライブ出力",
  "thread.showFullOutput": "出力全体を表示",
  "thread.fullOutputClipped": "先頭の {{shown}} 文字を表示しています",
};

export const streamingToolsKo: Record<StreamingToolsKey, string> = {
  "thread.liveOutput": "실시간 출력",
  "thread.showFullOutput": "전체 출력 보기",
  "thread.fullOutputClipped": "처음 {{shown}}자를 표시합니다",
};
