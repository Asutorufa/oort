/** Skill improvements proposed in chat: approval card, version history, setting (#265). */
import type { Message } from "./en";

export const skillHistoryEn = {
  "skills.history": "History",
  "skills.historyNone": "No earlier versions yet. Every change keeps the version it replaces.",
  "skills.version": "Version {{version}}",
  "skills.current": "Current",
  "skills.byUser": "Edited by you",
  "skills.byAgent": "Written by the assistant",
  "skills.openChat": "Open chat",
  "skills.showChanges": "What changed",
  "skills.firstVersion": "The oldest version kept.",
  "skills.restore": "Restore",
  "skills.restoreTitle": "Restore version {{version}}?",
  "skills.restoreBody": "It is saved as a new version, so you can go back. This would change now:",
  "skills.suggest": "Suggest skill improvements in chats",
  "skills.suggestHint": "In chats with the Self-config tools, the assistant may propose a skill change at the end of a task. Nothing is saved without your approval. Applies to new chats.",
  "approval.skill.toolsAdded": "Adds suggested tools: {{tools}}",
  "approval.skill.toolsRemoved": "Removes suggested tools: {{tools}}",
  "approval.skill.overridesFile": "This app skill will be used instead of the file {{path}}. The file itself does not change.",
  "approval.skill.fullText": "Full text after the change",
} as const;

export type SkillHistoryKey = keyof typeof skillHistoryEn;

export const skillHistoryJa: Record<SkillHistoryKey, Message> = {
  "skills.history": "履歴",
  "skills.historyNone": "以前のバージョンはまだありません。変更すると、変更前の内容がここに残ります。",
  "skills.version": "バージョン {{version}}",
  "skills.current": "現在",
  "skills.byUser": "自分で編集",
  "skills.byAgent": "アシスタントが作成",
  "skills.openChat": "会話を開く",
  "skills.showChanges": "変更内容",
  "skills.firstVersion": "残っている中で最も古いバージョンです。",
  "skills.restore": "復元",
  "skills.restoreTitle": "バージョン {{version}} を復元しますか？",
  "skills.restoreBody": "新しいバージョンとして保存されるので、後で元に戻せます。現在の内容は次のように変わります：",
  "skills.suggest": "会話中に Skill の改善を提案する",
  "skills.suggestHint": "「Self-config」ツールが有効な会話では、アシスタントが作業の最後に Skill の変更を提案することがあります。承認するまで保存されません。新しい会話から適用されます。",
  "approval.skill.toolsAdded": "想定するツールを追加：{{tools}}",
  "approval.skill.toolsRemoved": "想定するツールを削除：{{tools}}",
  "approval.skill.overridesFile": "ファイル {{path}} の代わりに、このアプリの Skill が使われます。ファイル自体は変わりません。",
  "approval.skill.fullText": "変更後の全文",
};

export const skillHistoryKo: Record<SkillHistoryKey, Message> = {
  "skills.history": "기록",
  "skills.historyNone": "아직 이전 버전이 없습니다. 변경하면 바뀌기 전 내용이 여기에 남습니다.",
  "skills.version": "버전 {{version}}",
  "skills.current": "현재",
  "skills.byUser": "직접 편집",
  "skills.byAgent": "어시스턴트가 작성",
  "skills.openChat": "대화 열기",
  "skills.showChanges": "변경 내용",
  "skills.firstVersion": "남아 있는 가장 오래된 버전입니다.",
  "skills.restore": "복원",
  "skills.restoreTitle": "버전 {{version}}을(를) 복원할까요?",
  "skills.restoreBody": "새 버전으로 저장되므로 나중에 되돌릴 수 있습니다. 현재 내용이 다음과 같이 바뀝니다:",
  "skills.suggest": "대화 중에 Skill 개선 제안하기",
  "skills.suggestHint": "Self-config 도구가 켜진 대화에서 어시스턴트가 작업 끝에 Skill 변경을 제안할 수 있습니다. 승인하기 전에는 저장되지 않습니다. 새 대화부터 적용됩니다.",
  "approval.skill.toolsAdded": "권장 도구 추가: {{tools}}",
  "approval.skill.toolsRemoved": "권장 도구 제거: {{tools}}",
  "approval.skill.overridesFile": "파일 {{path}} 대신 이 앱 Skill이 사용됩니다. 파일 자체는 바뀌지 않습니다.",
  "approval.skill.fullText": "변경 후 전체 내용",
};
