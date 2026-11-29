export const streamingToolsEn = {
  "thread.liveOutput": "Live output",
} as const;

export type StreamingToolsKey = keyof typeof streamingToolsEn;

export const streamingToolsJa: Record<StreamingToolsKey, string> = {
  "thread.liveOutput": "ライブ出力",
};

export const streamingToolsKo: Record<StreamingToolsKey, string> = {
  "thread.liveOutput": "실시간 출력",
};
