import type { LibraryItemSummary, LibraryListParams, LibraryTree } from "../api/library";

/** A part of the library, as its navigation offers them. */
export type LibraryScope =
  | { mode: "all" }
  | { mode: "pinned" }
  | { mode: "inbox" }
  | { mode: "recent" }
  | { mode: "notebook"; notebookId: string }
  | { mode: "section"; notebookId: string; sectionId: string };

/** The server's id of the inbox. */
const INBOX = "inbox";

/** What to ask the server for. */
export function scopeParams(scope: LibraryScope): Pick<LibraryListParams, "notebook_id" | "section_id" | "pinned"> {
  return {
    notebook_id: scope.mode === "notebook" ? scope.notebookId : scope.mode === "inbox" ? INBOX : undefined,
    section_id: scope.mode === "section" ? scope.sectionId : undefined,
    pinned: scope.mode === "pinned",
  };
}

/** The section a new note goes into: the first one of a notebook, and that of the inbox (`undefined`) without one. */
export function newNoteSection(tree: LibraryTree | null, scope: LibraryScope): string | undefined {
  if (scope.mode === "section") return scope.sectionId;
  if (scope.mode === "notebook") return tree?.notebooks.find((n) => n.id === scope.notebookId)?.sections[0]?.id;
  return undefined;
}

/** Where an item is listed. The inbox is one entry, whatever sections it has. */
export function scopeOfItem(item: Pick<LibraryItemSummary, "notebook_id" | "section_id">): LibraryScope {
  if (item.notebook_id === INBOX) return { mode: "inbox" };
  return { mode: "section", notebookId: item.notebook_id, sectionId: item.section_id };
}

/** `scope`, or everything once its notebook or section is gone. */
export function existingScope(tree: LibraryTree | null, scope: LibraryScope): LibraryScope {
  if (!tree || (scope.mode !== "notebook" && scope.mode !== "section")) return scope;
  const notebook = tree.notebooks.find((n) => n.id === scope.notebookId);
  const there = scope.mode === "notebook" ? notebook : notebook?.sections.find((s) => s.id === scope.sectionId);
  return there ? scope : { mode: "all" };
}

/** "Notebook" or "Notebook / Section"; `null` for the views across them. */
export function scopePath(tree: LibraryTree | null, scope: LibraryScope): string | null {
  if (scope.mode !== "notebook" && scope.mode !== "section") return null;
  const notebook = tree?.notebooks.find((n) => n.id === scope.notebookId);
  if (!notebook) return null;
  const section = scope.mode === "section" && notebook.sections.find((s) => s.id === scope.sectionId);
  return section ? `${notebook.name} / ${section.name}` : notebook.name;
}

export const sameScope = (a: LibraryScope, b: LibraryScope) => JSON.stringify(scopeParams(a)) === JSON.stringify(scopeParams(b)) && a.mode === b.mode;
