import type { Message } from "./en";

export const filesMentionsEn = {
  "composer.attachFile": "Attach image, PDF or text/code file",
  "composer.fileUnsupported": "Only PNG, JPEG, WebP, GIF, PDF and UTF-8 text/code files are supported",
  "composer.mentionFiles": "Workspace files",
  "composer.mentionNoMatch": "No matching files in workspace",
} as const satisfies Record<string, Message>;

export type FilesMentionsKey = keyof typeof filesMentionsEn;

export const filesMentionsJa: Record<FilesMentionsKey, Message> = {
  "composer.attachFile": "画像・PDF・テキスト/コードファイルを添付",
  "composer.fileUnsupported": "PNG・JPEG・WebP・GIF・PDF・UTF-8テキスト/コードファイルのみ対応しています",
  "composer.mentionFiles": "ワークスペースのファイル",
  "composer.mentionNoMatch": "一致するファイルがありません",
};

export const filesMentionsKo: Record<FilesMentionsKey, Message> = {
  "composer.attachFile": "이미지, PDF 또는 텍스트/코드 파일 첨부",
  "composer.fileUnsupported": "PNG, JPEG, WebP, GIF, PDF 및 UTF-8 텍스트/코드 파일만 지원됩니다",
  "composer.mentionFiles": "워크스페이스 파일",
  "composer.mentionNoMatch": "일치하는 파일이 없습니다",
};
