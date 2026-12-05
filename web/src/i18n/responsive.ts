/** i18n strings for mobile & tablet responsive navigation, drawers, and header overflow menus. */

export const responsiveEn = {
  "sidebar.openMenu": "Open menu",
  "chat.moreActions": "More actions",
  "head.sheetTitle": "Session & workspace",
  "head.panes": "Workspace panes",
  "head.forkAcp": "Fork ACP session",
  "head.acpSessionsSub": "Find and resume the agent's sessions",
} as const;

export type ResponsiveKey = keyof typeof responsiveEn;

export const responsiveJa: Record<ResponsiveKey, string> = {
  "sidebar.openMenu": "メニューを開く",
  "chat.moreActions": "その他の操作",
  "head.sheetTitle": "セッションとワークスペース",
  "head.panes": "ワークスペースのパネル",
  "head.forkAcp": "ACP セッションをフォーク",
  "head.acpSessionsSub": "エージェントのセッションを探して再開",
};

export const responsiveKo: Record<ResponsiveKey, string> = {
  "sidebar.openMenu": "메뉴 열기",
  "chat.moreActions": "더 보기",
  "head.sheetTitle": "세션 및 작업 공간",
  "head.panes": "작업 공간 패널",
  "head.forkAcp": "ACP 세션 포크",
  "head.acpSessionsSub": "에이전트 세션을 찾아 재개",
};
