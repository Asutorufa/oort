export const waitingStatusEn = {
  "thread.waiting.startingMcp": "Starting MCP server {{target}}…",
  "thread.waiting.startingMcpGeneric": "Starting MCP server…",
  "thread.waiting.connectingAcp": "Connecting to {{target}}…",
  "thread.waiting.connectingAcpGeneric": "Connecting to agent…",
  "thread.waiting.reviewingApproval": "Reviewing {{target}}…",
  "thread.waiting.reviewingApprovalGeneric": "Reviewing tool call…",
  "welcome.startingSession": "Starting session…",
  "welcome.startingMcp": { one: "Starting MCP server…", other: "Starting {{count}} MCP servers…" },
  "welcome.startingWorktree": "Creating worktree and starting session…",
  "welcome.startingAcp": "Starting {{name}}…",
} as const;

export type WaitingStatusKey = keyof typeof waitingStatusEn;

export const waitingStatusJa: Record<WaitingStatusKey, string> = {
  "thread.waiting.startingMcp": "MCP サーバー「{{target}}」を起動中…",
  "thread.waiting.startingMcpGeneric": "MCP サーバーを起動中…",
  "thread.waiting.connectingAcp": "{{target}} に接続中…",
  "thread.waiting.connectingAcpGeneric": "エージェントに接続中…",
  "thread.waiting.reviewingApproval": "「{{target}}」を審査中…",
  "thread.waiting.reviewingApprovalGeneric": "ツール呼び出しを審査中…",
  "welcome.startingSession": "セッションを開始中…",
  "welcome.startingMcp": "MCP サーバー（{{count}} 件）を起動中…",
  "welcome.startingWorktree": "ワークツリーを作成してセッションを開始中…",
  "welcome.startingAcp": "{{name}} を起動中…",
};

export const waitingStatusKo: Record<WaitingStatusKey, string> = {
  "thread.waiting.startingMcp": "MCP 서버 {{target}} 시작 중…",
  "thread.waiting.startingMcpGeneric": "MCP 서버 시작 중…",
  "thread.waiting.connectingAcp": "{{target}}에 연결 중…",
  "thread.waiting.connectingAcpGeneric": "에이전트에 연결 중…",
  "thread.waiting.reviewingApproval": "{{target}} 검토 중…",
  "thread.waiting.reviewingApprovalGeneric": "도구 호출 검토 중…",
  "welcome.startingSession": "세션 시작 중…",
  "welcome.startingMcp": "MCP 서버({{count}}개) 시작 중…",
  "welcome.startingWorktree": "워크트리 생성 및 세션 시작 중…",
  "welcome.startingAcp": "{{name}} 시작 중…",
};
