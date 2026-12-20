/** i18n strings for "Refresh tools & prompt" (rebuilding a chat's frozen prefix). */
import type { Message } from "./en";

export const refreshPrefixEn = {
  "refresh.action": "Refresh tools & prompt",
  "refresh.hint": "Apply the latest tools, connectors, bot settings and system prompt to this chat",
  "refresh.title": "Refresh tools & prompt?",
  "refresh.body": "This chat will use the latest tools, MCP connectors, bot settings and system prompt. The conversation so far stays as it is.",
  "refresh.costWarning": "The prompt cache of this chat starts over, so the next turn may use more tokens and cost more than usual. Later turns are cached again.",
  "refresh.confirm": "Refresh",
  "refresh.busy": "Refreshing…",
  "refresh.none": "No changes: tools and prompt are already up to date",
  "refresh.done": "Updated ({{summary}})",
  "refresh.added": "+{{n}} tools",
  "refresh.removed": "−{{n}} tools",
  "refresh.updated": "{{n}} tools changed",
  "refresh.prompt": "prompt updated",
  "refresh.promptKept": "prompt kept (older chat)",
  "refresh.unavailable": "Only Oort's own chats can be refreshed",
  "cmd.desc.refresh": "Reload the latest tools and prompt. The next turn rebuilds the cache.",
};

export type RefreshPrefixKey = keyof typeof refreshPrefixEn;

export const refreshPrefixJa: Record<RefreshPrefixKey, Message> = {
  "refresh.action": "ツールとプロンプトを更新",
  "refresh.hint": "最新のツール・コネクタ・ボット設定・システムプロンプトをこの会話に反映します",
  "refresh.title": "ツールとプロンプトを更新しますか？",
  "refresh.body": "この会話に最新のツール、MCP コネクタ、ボット設定、システムプロンプトを反映します。これまでの会話はそのまま残ります。",
  "refresh.costWarning": "この会話のプロンプトキャッシュが作り直されるため、次のターンはトークン消費とコスト（予算）が一時的に増えることがあります。その後のターンでは新しい内容が再びキャッシュされます。",
  "refresh.confirm": "更新",
  "refresh.busy": "更新中…",
  "refresh.none": "変更はありませんでした（ツールとプロンプトは最新です）",
  "refresh.done": "更新しました（{{summary}}）",
  "refresh.added": "+{{n}} ツール",
  "refresh.removed": "−{{n}} ツール",
  "refresh.updated": "{{n}} ツールを変更",
  "refresh.prompt": "プロンプト更新",
  "refresh.promptKept": "プロンプトは維持（古い会話）",
  "refresh.unavailable": "更新できるのは Oort 自身の会話だけです",
  "cmd.desc.refresh": "最新のツールとプロンプトを再読み込み。次回ターンのキャッシュが再構築されます",
};

export const refreshPrefixKo: Record<RefreshPrefixKey, Message> = {
  "refresh.action": "도구 및 프롬프트 새로고침",
  "refresh.hint": "최신 도구, 커넥터, 봇 설정, 시스템 프롬프트를 이 대화에 반영합니다",
  "refresh.title": "도구와 프롬프트를 새로고침할까요?",
  "refresh.body": "이 대화에 최신 도구, MCP 커넥터, 봇 설정, 시스템 프롬프트를 반영합니다. 지금까지의 대화는 그대로 남습니다.",
  "refresh.costWarning": "이 대화의 프롬프트 캐시가 새로 만들어지므로 다음 턴은 토큰 사용량과 비용(예산)이 일시적으로 늘 수 있습니다. 그 이후 턴은 다시 캐시됩니다.",
  "refresh.confirm": "새로고침",
  "refresh.busy": "새로고침 중…",
  "refresh.none": "변경 사항이 없습니다(도구와 프롬프트가 최신입니다)",
  "refresh.done": "업데이트했습니다({{summary}})",
  "refresh.added": "+{{n}}개 도구",
  "refresh.removed": "−{{n}}개 도구",
  "refresh.updated": "도구 {{n}}개 변경",
  "refresh.prompt": "프롬프트 업데이트",
  "refresh.promptKept": "프롬프트 유지(이전 대화)",
  "refresh.unavailable": "Oort 자체 대화만 새로고침할 수 있습니다",
  "cmd.desc.refresh": "최신 도구와 프롬프트를 다시 불러옵니다. 다음 턴에서 캐시가 다시 만들어집니다.",
};
