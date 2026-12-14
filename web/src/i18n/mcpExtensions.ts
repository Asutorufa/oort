import type { Message } from "./en";

export const mcpExtensionsEn = {
  "mcpAsk.from": "{{server}} asks while a tool runs",
  "mcpSkills.title": "From MCP servers",
  "mcpSkills.refresh": "Check servers",
  "mcpSkills.none": "No connected MCP server offers skills.",
  "mcpSkills.approve": "Approve",
  "mcpSkills.revoke": "Revoke",
  "mcpSkills.review": "Review",
  "mcpSkills.hide": "Hide",
  "mcpSkills.status.approved": "Approved",
  "mcpSkills.status.pending": "Needs approval",
  "mcpSkills.status.changed": "Changed — review again",
  "mcpSkills.status.dynamic": "Dynamic (cannot be approved)",
  "mcpSkills.status.invalid": "Failed verification",
  "mcpSkills.hint": "Skills from MCP servers are offered to sessions only after you approve them. An approval covers the exact files you reviewed; if the server changes them, the skill is held back until you approve it again.",
  "mcpSkills.note": "Served by the MCP server {{server}} and approved by you. Revoke it in “From MCP servers”.",
} as const satisfies Record<string, Message>;

export type McpExtensionsKey = keyof typeof mcpExtensionsEn;

export const mcpExtensionsJa: Record<McpExtensionsKey, Message> = {
  "mcpAsk.from": "{{server}} がツール実行中に質問しています",
  "mcpSkills.title": "MCP サーバーから",
  "mcpSkills.refresh": "サーバーを確認",
  "mcpSkills.none": "スキルを提供している MCP サーバーはありません。",
  "mcpSkills.approve": "承認",
  "mcpSkills.revoke": "取り消す",
  "mcpSkills.review": "内容を確認",
  "mcpSkills.hide": "閉じる",
  "mcpSkills.status.approved": "承認済み",
  "mcpSkills.status.pending": "承認が必要",
  "mcpSkills.status.changed": "変更あり — 再確認が必要",
  "mcpSkills.status.dynamic": "動的(承認できません)",
  "mcpSkills.status.invalid": "検証に失敗",
  "mcpSkills.hint": "MCP サーバーのスキルは、承認するまでセッションに提供されません。承認は確認したファイルそのものに対して行われ、サーバーがファイルを変更すると再承認するまで提供を止めます。",
  "mcpSkills.note": "MCP サーバー {{server}} が提供し、あなたが承認したスキルです。「MCP サーバーから」で取り消せます。",
};

export const mcpExtensionsKo: Record<McpExtensionsKey, Message> = {
  "mcpAsk.from": "{{server}}에서 도구 실행 중에 질문합니다",
  "mcpSkills.title": "MCP 서버에서",
  "mcpSkills.refresh": "서버 확인",
  "mcpSkills.none": "스킬을 제공하는 MCP 서버가 없습니다.",
  "mcpSkills.approve": "승인",
  "mcpSkills.revoke": "취소",
  "mcpSkills.review": "내용 확인",
  "mcpSkills.hide": "닫기",
  "mcpSkills.status.approved": "승인됨",
  "mcpSkills.status.pending": "승인 필요",
  "mcpSkills.status.changed": "변경됨 — 다시 확인 필요",
  "mcpSkills.status.dynamic": "동적(승인 불가)",
  "mcpSkills.status.invalid": "검증 실패",
  "mcpSkills.hint": "MCP 서버의 스킬은 승인하기 전까지 세션에 제공되지 않습니다. 승인은 확인한 파일 그대로에 대해 이루어지며, 서버가 파일을 바꾸면 다시 승인할 때까지 제공하지 않습니다.",
  "mcpSkills.note": "MCP 서버 {{server}}가 제공하고 사용자가 승인한 스킬입니다. “MCP 서버에서”에서 취소할 수 있습니다.",
};
