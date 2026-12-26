/** Chat scenes (#309): the picker in Settings → General & appearance. */
export const chatSceneEn = {
  "scene.title": "Chat scene",
  "scene.desc": "An animated scene over the chat. It goes away while something waits for your approval, and when your system asks for reduced motion.",
  "scene.off": "Off",
  "scene.missing": "{{name}} (plugin is off)",
  "scene.auto": "Auto (seasonal)",
  "scene.spring-sakura": "Spring petals",
  "scene.summer-water": "Summer water",
  "scene.autumn-leaves": "Autumn leaves",
  "scene.winter-snow": "Winter snow",
} as const;

export type ChatSceneKey = keyof typeof chatSceneEn;

export const chatSceneJa: Record<ChatSceneKey, string> = {
  "scene.title": "チャットシーン",
  "scene.desc": "チャットの上に動く情景を表示します。承認待ちの間と、OS の設定で視差効果を減らしているときは表示されません。",
  "scene.off": "オフ",
  "scene.missing": "{{name}}（プラグインがオフ）",
  "scene.auto": "自動（季節）",
  "scene.spring-sakura": "春の桜",
  "scene.summer-water": "夏の水辺",
  "scene.autumn-leaves": "秋の落ち葉",
  "scene.winter-snow": "冬の雪",
};

export const chatSceneKo: Record<ChatSceneKey, string> = {
  "scene.title": "채팅 장면",
  "scene.desc": "채팅 위에 움직이는 장면을 표시합니다. 승인을 기다리는 동안과 시스템에서 동작 줄이기를 켠 경우에는 표시되지 않습니다.",
  "scene.off": "끄기",
  "scene.missing": "{{name}} (플러그인 꺼짐)",
  "scene.auto": "자동 (계절)",
  "scene.spring-sakura": "봄 벚꽃",
  "scene.summer-water": "여름 물가",
  "scene.autumn-leaves": "가을 낙엽",
  "scene.winter-snow": "겨울 눈",
};
