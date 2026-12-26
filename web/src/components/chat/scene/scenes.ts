/** Which chat scene (#309) shows, and when. Kept in this browser, like the theme. */

export type BuiltinId = "spring-sakura" | "summer-water" | "autumn-leaves" | "winter-snow";
/** A scene of the plugin before the slash. */
export type PluginSceneId = `plugin:${string}/${string}`;
/** `auto`: the scene whose season it is, if any. */
export type ScenePreference = "off" | "auto" | BuiltinId | PluginSceneId;
/** In the chats of a bot, also `own`: the scene that is about that bot. */
export type BotScene = ScenePreference | "own";

export interface Scene {
  id: BuiltinId | PluginSceneId | "own";
  /** `MM-DD..MM-DD`, both days included; it may run over New Year. */
  schedule?: string | null;
  /** Where the server has its page, for one of a plugin or made by a bot, and what it is called. */
  page?: { url: string; name: string };
}

/** One for each season of the northern half of the world, so that `auto` always has one. */
export const SCENES: readonly (Scene & { id: BuiltinId })[] = [
  { id: "spring-sakura", schedule: "03-01..05-31" },
  { id: "summer-water", schedule: "06-01..08-31" },
  { id: "autumn-leaves", schedule: "09-01..11-30" },
  { id: "winter-snow", schedule: "12-01..02-29" },
];

const DAYS = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/** `MM-DD` as a number that sorts like the calendar. */
function day(text: string): number | null {
  const m = /^(\d{2})-(\d{2})$/.exec(text);
  if (!m) return null;
  const [month, date] = [Number(m[1]), Number(m[2])];
  return month >= 1 && month <= 12 && date >= 1 && date <= DAYS[month - 1] ? month * 100 + date : null;
}

/** Whether `schedule` covers `now`, by the calendar of this device. Never for a malformed one. */
export function inSeason(schedule: string, now: Date): boolean {
  const parts = schedule.split("..").map(day);
  const [from, to] = parts;
  if (parts.length !== 2 || from === null || to === null) return false;
  const today = (now.getMonth() + 1) * 100 + now.getDate();
  return from <= to ? from <= today && today <= to : today >= from || today <= to;
}

/** The scene to show. The first one wins when seasons overlap. */
export function pickScene(preference: ScenePreference, now: Date, scenes: readonly Scene[] = SCENES): Scene | null {
  if (preference === "off") return null;
  if (preference === "auto") return scenes.find((s) => s.schedule && inSeason(s.schedule, now)) ?? null;
  return scenes.find((s) => s.id === preference) ?? null;
}

const PLUGIN_SCENE = /^plugin:[a-z0-9-]{1,64}\/[a-z0-9-]{1,64}$/;

export const isPluginScene = (id: string): id is PluginSceneId => PLUGIN_SCENE.test(id);

/** A saved value; anything unknown is off. A plugin's scene stays chosen while its plugin is off. */
export function parsePreference(value: string | null): ScenePreference {
  return value !== null && (value === "auto" || isPluginScene(value) || SCENES.some((s) => s.id === value)) ? (value as ScenePreference) : "off";
}

/** What is saved with a bot; `null` when it follows the app. */
export const parseBotScene = (value: string | null | undefined): BotScene | null => (value ? (value === "own" ? value : parsePreference(value)) : null);

/** What shows in a chat: what was chosen for its bot, else what the user chose for the app. */
export const sceneFor = (ofBot: string | null | undefined, preference: ScenePreference): BotScene => parseBotScene(ofBot) ?? preference;

/**
 * All scenes there are. Those of plugins come first: somebody installed them, and `auto` would
 * never get to them behind the built-in ones, which cover the whole year.
 */
export function allScenes(fromPlugins: readonly { plugin_id: string; id: string; name: string; schedule?: string | null }[], url: (pluginId: string, id: string) => string): readonly Scene[] {
  return [...fromPlugins.map((s): Scene => ({ id: `plugin:${s.plugin_id}/${s.id}`, schedule: s.schedule, page: { url: url(s.plugin_id, s.id), name: s.name } })), ...SCENES];
}
