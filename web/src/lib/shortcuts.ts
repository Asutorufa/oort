import { useEffect, useRef } from "react";

export const IS_MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);

export interface KeyCombo {
  /** Key value (compared case-insensitively for letters). */
  key: string;
  /** Primary modifier: ⌘ on macOS, Ctrl on Windows/Linux. */
  mod?: boolean;
  shift?: boolean;
  alt?: boolean;
}

export type ShortcutId =
  | "commandPalette"
  | "newChat"
  | "shortcutsHelp"
  | "stopGeneration"
  | "toggleInspector"
  | "toggleChanges"
  | "toggleTerminal"
  | "toggleLibraryEdit"
  | "toggleSettings"
  | "prevSession"
  | "nextSession"
  | "closeOverlay";

export type ShortcutCategory = "navigation" | "chat" | "panels" | "general";

export interface ShortcutDefinition {
  id: ShortcutId;
  category: ShortcutCategory;
  combos: KeyCombo[];
  /** When false, single-key shortcuts are ignored while focus is inside editable inputs. */
  allowInInput: boolean;
}

export const SHORTCUTS: Record<ShortcutId, ShortcutDefinition> = {
  commandPalette: {
    id: "commandPalette",
    category: "navigation",
    combos: [{ key: "k", mod: true }],
    allowInInput: true,
  },
  newChat: {
    id: "newChat",
    category: "chat",
    combos: [{ key: "n", mod: true }],
    allowInInput: true,
  },
  shortcutsHelp: {
    id: "shortcutsHelp",
    category: "general",
    combos: [{ key: "/", mod: true }, { key: "?" }],
    allowInInput: false,
  },
  stopGeneration: {
    id: "stopGeneration",
    category: "chat",
    combos: [{ key: ".", mod: true }],
    allowInInput: true,
  },
  toggleInspector: {
    id: "toggleInspector",
    category: "panels",
    combos: [{ key: "i", mod: true, shift: true }],
    allowInInput: true,
  },
  toggleChanges: {
    id: "toggleChanges",
    category: "panels",
    combos: [{ key: "g", mod: true, shift: true }],
    allowInInput: true,
  },
  toggleTerminal: {
    id: "toggleTerminal",
    category: "panels",
    combos: [{ key: "`", mod: true }],
    allowInInput: true,
  },
  toggleLibraryEdit: {
    id: "toggleLibraryEdit",
    category: "panels",
    combos: [{ key: "e", mod: true }],
    allowInInput: true,
  },
  toggleSettings: {
    id: "toggleSettings",
    category: "general",
    combos: [{ key: ",", mod: true }],
    allowInInput: true,
  },
  prevSession: {
    id: "prevSession",
    category: "navigation",
    combos: [{ key: "[", mod: true }],
    allowInInput: true,
  },
  nextSession: {
    id: "nextSession",
    category: "navigation",
    combos: [{ key: "]", mod: true }],
    allowInInput: true,
  },
  closeOverlay: {
    id: "closeOverlay",
    category: "general",
    combos: [{ key: "Escape" }],
    allowInInput: true,
  },
};

const KEY_LABELS: Record<string, string> = {
  Escape: "Esc",
  Enter: "↵",
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  Backspace: "⌫",
  Tab: "Tab",
};

/** Returns individual platform-aware keycap tokens for rendering inside `<kbd>` badges. */
export function formatKeycaps(combo: KeyCombo, mac = IS_MAC): string[] {
  const caps: string[] = [];
  if (combo.mod) caps.push(mac ? "⌘" : "Ctrl");
  if (combo.alt) caps.push(mac ? "⌥" : "Alt");
  if (combo.shift) caps.push(mac ? "⇧" : "Shift");
  const keyLabel = KEY_LABELS[combo.key] ?? (combo.key.length === 1 ? combo.key.toUpperCase() : combo.key);
  caps.push(keyLabel);
  return caps;
}

/** Compact text label for tooltips and `title` attributes (e.g. `⌘,` or `Ctrl+,`). */
export function formatShortcut(combo: KeyCombo, mac = IS_MAC): string {
  const caps = formatKeycaps(combo, mac);
  return mac ? caps.join("") : caps.join("+");
}

/** Label of the shortcut that opens and closes settings (⌘, or Ctrl+,). */
export const SETTINGS_SHORTCUT = formatShortcut(SHORTCUTS.toggleSettings.combos[0]);

/** Label of the shortcut that opens and closes the command palette (⌘K or Ctrl+K). */
export const COMMAND_PALETTE_SHORTCUT = formatShortcut(SHORTCUTS.commandPalette.combos[0]);

/** Label of the shortcut that starts a new chat (⌘N or Ctrl+N). */
export const NEW_CHAT_SHORTCUT = formatShortcut(SHORTCUTS.newChat.combos[0]);

/** Label of the shortcut between reading and editing a Library item (⌘E or Ctrl+E). */
export const LIBRARY_EDIT_SHORTCUT = formatShortcut(SHORTCUTS.toggleLibraryEdit.combos[0]);

/** Returns true while an IME composition (CJK input) is active. */
export function isImeComposing(e: KeyboardEvent): boolean {
  return e.isComposing || e.keyCode === 229;
}

/** Returns true when keyboard focus is inside a text input, textarea, select, or contenteditable element. */
export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.isContentEditable) return true;
  return target.closest('[contenteditable="true"], [contenteditable=""]') !== null;
}

/** Checks whether a keyboard event matches a specific key combination. */
export function matchesCombo(e: KeyboardEvent, combo: KeyCombo): boolean {
  const hasMod = e.metaKey || e.ctrlKey;
  if (!!combo.mod !== hasMod) return false;
  if (!!combo.alt !== e.altKey) return false;

  // For single punctuation keys that require Shift on standard keyboards (like `?`),
  // match the produced character without rejecting `e.shiftKey`.
  const isShiftedChar = !combo.mod && !combo.alt && combo.shift === undefined && combo.key.length === 1 && !/[a-zA-Z0-9]/.test(combo.key);
  if (!isShiftedChar && !!combo.shift !== e.shiftKey) return false;

  if (combo.key.length === 1) {
    return e.key.toLowerCase() === combo.key.toLowerCase();
  }
  return e.key === combo.key;
}

export type ShortcutHandlers = Partial<Record<ShortcutId, (e: KeyboardEvent) => boolean | void>>;

/**
 * Registers a single capture-phase global keyboard listener with IME and input-focus guards.
 * Returning `false` from a handler skips `e.preventDefault()` (e.g. when no overlay is open for `Esc`).
 */
export function useGlobalShortcuts(handlers: ShortcutHandlers) {
  const handlersRef = useRef(handlers);
  handlersRef.current = handlers;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (isImeComposing(e)) return;

      const editable = isEditableTarget(e.target);
      // Inside the terminal drawer keys belong to the shell (Ctrl+K, Ctrl+[ …), except the
      // shortcut that closes it.
      const inTerminal = e.target instanceof Element && e.target.closest(".xterm") !== null;
      const current = handlersRef.current;

      for (const def of Object.values(SHORTCUTS)) {
        const handler = current[def.id];
        if (!handler) continue;
        if (inTerminal && def.id !== "toggleTerminal") continue;

        for (const combo of def.combos) {
          // Single-key shortcuts (no primary modifier) never fire inside text inputs.
          if (!combo.mod && !def.allowInInput && editable) continue;
          if (!matchesCombo(e, combo)) continue;

          const handled = handler(e);
          if (handled !== false) {
            e.preventDefault();
          }
          return;
        }
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);
}
