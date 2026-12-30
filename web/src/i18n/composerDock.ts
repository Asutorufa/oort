/** The composer's toolbar: the `+` menu, settings and the model menu. */
export const composerDockEn = {
  "composer.add": "Add to message",
  "composer.settings": "Tools and settings",
  "composer.settingsOn": "{{count}} on",
  "composer.mode": "Mode",
  "composer.leavePlan": "Leave Plan mode (back to Act)",
  "composer.webSearchHint": "Lets the model search through its provider",
  "picker.filter": "Filter models…",
  "picker.loadingModels": "Loading models…",
  "picker.noMatch": "No matches",
  "picker.search": "Filter…",
  "picker.newItem": "New (not saved yet)",
  "presets.search": "Search presets and bots…",
  "bots.search": "Search bots…",
  "picker.agentModel": "The agent chooses its model.",
  "presets.fixesTools": "A preset fixes the tools of the chat.",
  "presets.clear": "Stop using the preset {{name}}",
} as const;

export type ComposerDockKey = keyof typeof composerDockEn;

export const composerDockJa: Record<ComposerDockKey, string> = {
  "composer.add": "メッセージに追加",
  "composer.settings": "ツールと設定",
  "composer.settingsOn": "{{count}} 件オン",
  "composer.mode": "モード",
  "composer.leavePlan": "Plan モードを終了（Act に戻す）",
  "composer.webSearchHint": "プロバイダの検索機能をモデルが使えるようにします",
  "picker.filter": "モデルを絞り込む…",
  "picker.loadingModels": "モデル一覧を読み込み中…",
  "picker.noMatch": "一致するものがありません",
  "picker.search": "絞り込み…",
  "picker.newItem": "新規（未保存）",
  "presets.search": "プリセットやボットを検索…",
  "bots.search": "ボットを検索…",
  "picker.agentModel": "モデルはエージェント側で決まります。",
  "presets.fixesTools": "ツールはプリセットの設定で固定されます。",
  "presets.clear": "プリセット「{{name}}」を解除",
};

export const composerDockKo: Record<ComposerDockKey, string> = {
  "composer.add": "메시지에 추가",
  "composer.settings": "도구 및 설정",
  "composer.settingsOn": "{{count}}개 켜짐",
  "composer.mode": "모드",
  "composer.leavePlan": "Plan 모드 종료(Act로 돌아가기)",
  "composer.webSearchHint": "모델이 제공자의 검색 기능을 쓸 수 있게 합니다",
  "picker.filter": "모델 필터…",
  "picker.loadingModels": "모델 목록 불러오는 중…",
  "picker.noMatch": "일치하는 항목이 없습니다",
  "picker.search": "필터…",
  "picker.newItem": "새 항목 (저장 전)",
  "presets.search": "프리셋과 봇 검색…",
  "bots.search": "봇 검색…",
  "picker.agentModel": "모델은 에이전트가 정합니다.",
  "presets.fixesTools": "도구는 프리셋 설정으로 고정됩니다.",
  "presets.clear": "프리셋 {{name}} 해제",
};
