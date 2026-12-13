import type { Message } from "./en";

export const filesMentionsEn = {
  "composer.attachFile": "Attach image, PDF or text/code file",
  "composer.fileUnsupported": "Only PNG, JPEG, WebP, GIF, PDF and UTF-8 text/code files are supported",
  "composer.mentionFiles": "Workspace files",
  "composer.mentionNoMatch": "No matching files in workspace",
  "composer.mentionSessions": "Past sessions",
  "composer.sessionModeSummary": "Summary",
  "composer.sessionModeLastTurn": "Last turn",
  "composer.sessionModeRecentTurns": "Recent",
  "composer.sessionSwitchMode": "Switch context mode ({mode})",
  "composer.sessionSameProject": "Project",
  "composer.sessionTokens": "~{count} tok",
  "composer.sessionTurns": "{count} turns",
  "composer.sessionHasSummary": "Summary",
  "thread.referencedSession": "Referenced session",
  "thread.openSession": "Open session",
  "thread.sessionPreviewTitle": "Referenced session context",
  "thread.sessionUpdated": "Updated {date}",
} as const satisfies Record<string, Message>;

export type FilesMentionsKey = keyof typeof filesMentionsEn;

export const filesMentionsJa: Record<FilesMentionsKey, Message> = {
  "composer.attachFile": "画像・PDF・テキスト/コードファイルを添付",
  "composer.fileUnsupported": "PNG・JPEG・WebP・GIF・PDF・UTF-8テキスト/コードファイルのみ対応しています",
  "composer.mentionFiles": "ワークスペースのファイル",
  "composer.mentionNoMatch": "一致するファイルがありません",
  "composer.mentionSessions": "過去のセッション",
  "composer.sessionModeSummary": "要約",
  "composer.sessionModeLastTurn": "最終ターン",
  "composer.sessionModeRecentTurns": "直近",
  "composer.sessionSwitchMode": "コンテキストモードを切替 ({mode})",
  "composer.sessionSameProject": "プロジェクト",
  "composer.sessionTokens": "約{count} tok",
  "composer.sessionTurns": "{count} ターン",
  "composer.sessionHasSummary": "要約あり",
  "thread.referencedSession": "参照セッション",
  "thread.openSession": "セッションを開く",
  "thread.sessionPreviewTitle": "参照セッションのコンテキスト",
  "thread.sessionUpdated": "更新: {date}",
};

export const filesMentionsKo: Record<FilesMentionsKey, Message> = {
  "composer.attachFile": "이미지, PDF 또는 텍스트/코드 파일 첨부",
  "composer.fileUnsupported": "PNG, JPEG, WebP, GIF, PDF 및 UTF-8 텍스트/코드 파일만 지원됩니다",
  "composer.mentionFiles": "워크스페이스 파일",
  "composer.mentionNoMatch": "일치하는 파일이 없습니다",
  "composer.mentionSessions": "이전 세션",
  "composer.sessionModeSummary": "요약",
  "composer.sessionModeLastTurn": "마지막 턴",
  "composer.sessionModeRecentTurns": "최근",
  "composer.sessionSwitchMode": "컨텍스트 모드 전환 ({mode})",
  "composer.sessionSameProject": "프로젝트",
  "composer.sessionTokens": "~{count} tok",
  "composer.sessionTurns": "{count}턴",
  "composer.sessionHasSummary": "요약 있음",
  "thread.referencedSession": "참조된 세션",
  "thread.openSession": "세션 열기",
  "thread.sessionPreviewTitle": "참조된 세션 컨텍스트",
  "thread.sessionUpdated": "업데이트: {date}",
};
