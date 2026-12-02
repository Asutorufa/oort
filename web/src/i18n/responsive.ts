/** i18n strings for mobile & tablet responsive navigation, drawers, and header overflow menus. */

export const responsiveEn = {
  "sidebar.openMenu": "Open menu",
  "chat.moreActions": "More actions",
} as const;

export type ResponsiveKey = keyof typeof responsiveEn;

export const responsiveJa: Record<ResponsiveKey, string> = {
  "sidebar.openMenu": "メニューを開く",
  "chat.moreActions": "その他の操作",
};

export const responsiveKo: Record<ResponsiveKey, string> = {
  "sidebar.openMenu": "메뉴 열기",
  "chat.moreActions": "더 보기",
};
