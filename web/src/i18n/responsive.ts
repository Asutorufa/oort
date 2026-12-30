/** i18n strings for mobile & tablet responsive navigation, drawers, and header overflow menus. */

export const responsiveEn = {
  "sidebar.openMenu": "Open menu",
  "chat.moreActions": "More actions",
  "head.sheetTitle": "Session & workspace",
  "head.panes": "Workspace panes",
  "head.forkAcp": "Fork ACP session",
  "head.acpSessionsSub": "Find and resume the agent's sessions",
  "head.env": "Session environment",
  "head.agent": "Agent",
  "head.automation": "Automation",
  "head.worktreeOf": "Worktree of {{base}}",
  "head.bgTasks": "Background tasks ({{count}})",
} as const;

export type ResponsiveKey = keyof typeof responsiveEn;

export const responsiveJa: Record<ResponsiveKey, string> = {
  "sidebar.openMenu": "メニューを開く",
  "chat.moreActions": "その他の操作",
  "head.sheetTitle": "セッションとワークスペース",
  "head.panes": "ワークスペースのパネル",
  "head.forkAcp": "ACP セッションをフォーク",
  "head.acpSessionsSub": "エージェントのセッションを探して再開",
  "head.env": "セッションの環境",
  "head.agent": "エージェント",
  "head.automation": "自動化",
  "head.worktreeOf": "{{base}} の Worktree",
  "head.bgTasks": "バックグラウンドタスク ({{count}})",
};

export const responsiveKo: Record<ResponsiveKey, string> = {
  "sidebar.openMenu": "메뉴 열기",
  "chat.moreActions": "더 보기",
  "head.sheetTitle": "세션 및 작업 공간",
  "head.panes": "작업 공간 패널",
  "head.forkAcp": "ACP 세션 포크",
  "head.acpSessionsSub": "에이전트 세션을 찾아 재개",
  "head.env": "세션 환경",
  "head.agent": "에이전트",
  "head.automation": "자동화",
  "head.worktreeOf": "{{base}}의 Worktree",
  "head.bgTasks": "백그라운드 작업 ({{count}})",
};
