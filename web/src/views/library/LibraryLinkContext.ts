import { createContext, useContext } from "react";

export interface LibraryLinkTarget {
  id: string;
  heading?: string;
  lineStart?: number;
  lineEnd?: number;
}

export interface LibraryScrollTarget {
  heading?: string;
  lineStart?: number;
  lineEnd?: number;
  seq: number;
}

/**
 * Navigation handler for `library:<id>#...` links rendered inside Markdown.
 * Provided by `LibraryView` (in-place switch + scroll) and `ChatView` (side-pane open + scroll).
 */
export const LibraryLinkContext = createContext<((target: LibraryLinkTarget) => void) | null>(null);

export const useLibraryLinkHandler = () => useContext(LibraryLinkContext);

/** Prevents nested hover preview popovers inside an already-open preview popover. */
export const InLibraryPreviewContext = createContext(false);

let pendingLibraryAnchor: LibraryLinkTarget | null = null;

export function setPendingLibraryAnchor(target: LibraryLinkTarget | null): void {
  pendingLibraryAnchor = target;
}

export function consumePendingLibraryAnchor(itemId: string): LibraryLinkTarget | null {
  if (!pendingLibraryAnchor || pendingLibraryAnchor.id !== itemId) return null;
  const hit = pendingLibraryAnchor;
  pendingLibraryAnchor = null;
  return hit;
}
