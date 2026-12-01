export const attachmentsEn = {
  "attachment.download": "Download",
  "attachment.play": "Play",
  "attachment.pause": "Pause",
  "attachment.seek": "Playback position",
  "attachment.preview": "Preview",
  "attachment.copyPath": "Copy path",
  "attachment.pathCopied": "Workspace path copied",
} as const;

export type AttachmentsKey = keyof typeof attachmentsEn;

export const attachmentsJa: Record<AttachmentsKey, string> = {
  "attachment.download": "ダウンロード",
  "attachment.play": "再生",
  "attachment.pause": "一時停止",
  "attachment.seek": "再生位置",
  "attachment.preview": "プレビュー",
  "attachment.copyPath": "パスをコピー",
  "attachment.pathCopied": "ワークスペース内のパスをコピーしました",
};

export const attachmentsKo: Record<AttachmentsKey, string> = {
  "attachment.download": "다운로드",
  "attachment.play": "재생",
  "attachment.pause": "일시정지",
  "attachment.seek": "재생 위치",
  "attachment.preview": "미리보기",
  "attachment.copyPath": "경로 복사",
  "attachment.pathCopied": "작업 공간 경로를 복사했습니다",
};
