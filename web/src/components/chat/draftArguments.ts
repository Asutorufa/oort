import type { LiveDraft } from "../../hooks/useSessionStream";

/**
 * The arguments a plain call shows while the model writes it: only its target
 * (`{ path: "a.rs" }`), since the arguments themselves are never sent before the commit.
 */
export function lightArguments(light: NonNullable<LiveDraft["light"]>): Record<string, string> {
  return light.target ? { [light.target[0]]: light.target[1] } : {};
}
