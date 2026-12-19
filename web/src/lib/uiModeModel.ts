/** Pure rules of the Everyday / Workbench view mode (#255), kept free of React and the API. */

export type UiMode = "everyday" | "workbench";

export const UI_MODES: readonly UiMode[] = ["everyday", "workbench"];

export function parseUiMode(v: unknown): UiMode | null {
  return v === "everyday" || v === "workbench" ? v : null;
}

export interface UiModeState {
  mode: UiMode;
  /** The user picked a mode (here or in another browser): no first-run choice. */
  chosen: boolean;
}

/**
 * Settles the mode from the server's saved value and this browser's cached one. The server wins;
 * a choice only this browser knows (made while offline, or before the server kept it) is sent up.
 * Nothing chosen anywhere keeps today's Workbench, so existing users see no change.
 */
export function reconcileUiMode(server: UiMode | null, local: UiMode | null): UiModeState & { push: UiMode | null } {
  if (server) return { mode: server, chosen: true, push: null };
  if (local) return { mode: local, chosen: true, push: local };
  return { mode: "workbench", chosen: false, push: null };
}

/** First run: nothing chosen yet and no model provider configured. */
export function needsOnboarding(state: UiModeState, loaded: boolean, providerCount: number | null): boolean {
  return loaded && !state.chosen && providerCount === 0;
}
