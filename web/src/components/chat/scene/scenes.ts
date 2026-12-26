/** Which chat scene (#309) shows, and when. Kept in this browser, like the theme. */

export type SceneId = "spring-sakura" | "summer-water" | "autumn-leaves" | "winter-snow";
/** `auto`: the scene whose season it is, if any. */
export type ScenePreference = "off" | "auto" | SceneId;

export interface Scene {
  id: SceneId;
  /** `MM-DD..MM-DD`, both days included; it may run over New Year. */
  schedule?: string;
}

/** One for each season of the northern half of the world, so that `auto` always has one. */
export const SCENES: readonly Scene[] = [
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

/** A saved value; anything unknown is off. */
export function parsePreference(value: string | null): ScenePreference {
  return value === "auto" || SCENES.some((s) => s.id === value) ? (value as ScenePreference) : "off";
}
