/**
 * Attributes that keep password managers (Bitwarden, 1Password, LastPass) and browser autofill
 * from scanning non-credential editors, search inputs, and terminal helpers.
 */
export const NO_AUTOFILL_PROPS = {
  autoComplete: "off",
  "data-bwignore": "true",
  "data-1p-ignore": "true",
  "data-lpignore": "true",
} as const;

/** Imperatively marks an element (e.g. xterm's `.xterm-helper-textarea`) to skip autofill scans. */
export function applyNoAutofill(el: Element | null): void {
  if (!el) return;
  el.setAttribute("autocomplete", "off");
  el.setAttribute("data-bwignore", "true");
  el.setAttribute("data-1p-ignore", "true");
  el.setAttribute("data-lpignore", "true");
}
