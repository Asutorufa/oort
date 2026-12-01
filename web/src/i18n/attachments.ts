export const attachmentsEn = {
  "attachment.download": "Download",
  "attachment.preview": "Preview",
  "attachment.copyPath": "Copy path",
  "attachment.pathCopied": "Workspace path copied",
} as const;

export type AttachmentsKey = keyof typeof attachmentsEn;

export const attachmentsJa: Record<AttachmentsKey, string> = {
  "attachment.download": "ダウンロード",
  "attachment.preview": "プレビュー",
  "attachment.copyPath": "パスをコピー",
  "attachment.pathCopied": "ワークスペース内のパスをコピーしました",
};

export const attachmentsKo: Record<AttachmentsKey, string> = {
  "attachment.download": "다운로드",
  "attachment.preview": "미리보기",
  "attachment.copyPath": "경로 복사",
  "attachment.pathCopied": "작업 공간 경로를 복사했습니다",
};
