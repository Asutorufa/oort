export const settingsLayoutEn = {
  "settings.backToList": "Back to list",
} as const;

export type SettingsLayoutKey = keyof typeof settingsLayoutEn;

export const settingsLayoutJa: Record<SettingsLayoutKey, string> = {
  "settings.backToList": "一覧に戻る",
};

export const settingsLayoutKo: Record<SettingsLayoutKey, string> = {
  "settings.backToList": "목록으로 돌아가기",
};
