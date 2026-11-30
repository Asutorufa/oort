export const notificationsEn = {
  "notify.needsApproval": "Waiting for approval",
  "notify.completed": "Completed",
  "notify.failed": "Failed",
  "settings.notify": "Desktop notifications",
  "settings.notify.desc": "Tell me when a chat finishes, fails or needs approval.",
  "settings.notify.denied": "Notifications are blocked for this site. Allow them in your browser settings, then turn this on.",
  "settings.notify.unsupported": "This browser can't show notifications here. They need HTTPS or localhost.",
  "settings.notify.scope": "Notify",
  "settings.notify.scope.desc": "In-app messages always appear for chats you aren't viewing.",
  "settings.notify.scope.hidden": "When the tab is hidden",
  "settings.notify.scope.background": "Also for other chats",
  "sidebar.draft": "Unsent draft",
  "sidebar.unread": "Unread",
} as const;

export type NotificationsKey = keyof typeof notificationsEn;

export const notificationsJa: Record<NotificationsKey, string> = {
  "notify.needsApproval": "承認待ちです",
  "notify.completed": "完了しました",
  "notify.failed": "失敗しました",
  "settings.notify": "デスクトップ通知",
  "settings.notify.desc": "チャットが完了・失敗したときや、承認が必要になったときに知らせます。",
  "settings.notify.denied": "このサイトの通知はブロックされています。ブラウザの設定で許可してから、オンにしてください。",
  "settings.notify.unsupported": "このブラウザではここで通知を表示できません。HTTPS または localhost が必要です。",
  "settings.notify.scope": "通知するタイミング",
  "settings.notify.scope.desc": "表示していないチャットのアプリ内メッセージは常に表示されます。",
  "settings.notify.scope.hidden": "タブが非表示のとき",
  "settings.notify.scope.background": "他のチャットでも",
  "sidebar.draft": "未送信の下書き",
  "sidebar.unread": "未読",
};

export const notificationsKo: Record<NotificationsKey, string> = {
  "notify.needsApproval": "승인 대기 중",
  "notify.completed": "완료됨",
  "notify.failed": "실패함",
  "settings.notify": "데스크톱 알림",
  "settings.notify.desc": "채팅이 완료되거나 실패할 때, 또는 승인이 필요할 때 알려 줍니다.",
  "settings.notify.denied": "이 사이트의 알림이 차단되어 있습니다. 브라우저 설정에서 허용한 뒤 켜 주세요.",
  "settings.notify.unsupported": "이 브라우저는 여기에서 알림을 표시할 수 없습니다. HTTPS 또는 localhost가 필요합니다.",
  "settings.notify.scope": "알림 시점",
  "settings.notify.scope.desc": "보고 있지 않은 채팅의 앱 내 메시지는 항상 표시됩니다.",
  "settings.notify.scope.hidden": "탭이 숨겨졌을 때",
  "settings.notify.scope.background": "다른 채팅도 포함",
  "sidebar.draft": "보내지 않은 초안",
  "sidebar.unread": "읽지 않음",
};
