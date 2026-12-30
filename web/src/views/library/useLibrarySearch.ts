import { useCallback, useEffect, useRef, useState } from "react";
import { library, type LibraryItemSummary } from "../../api";
import { scopeParams, type LibraryScope } from "../../lib/libraryScope";

const ALL: LibraryScope = { mode: "all" };

interface Found {
  /** What was asked for: until the answer to a new question is there, the rows are of the one before. */
  key: string;
  items: LibraryItemSummary[];
  cursor: string | null;
}

/**
 * The items matching `query` anywhere, or without it the latest ones of `scope`. `items` is `null`
 * until the first answer; `settled` tells whether they answer the current question.
 */
export function useLibraryItems(query: string, scope: LibraryScope, { limit, delay, enabled = true }: { limit: number; delay: number; enabled?: boolean }) {
  const [found, setFound] = useState<Found | null>(null);
  const q = query.trim();
  const params = JSON.stringify(scopeParams(scope));
  const key = q ? `q:${q}` : params;
  const request = useRef<AbortController | null>(null);

  useEffect(() => {
    if (!enabled) return;
    const ctrl = new AbortController();
    request.current = ctrl;
    const timer = window.setTimeout(
      () => {
        const rows = q
          ? library.searchItems({ q, limit }, ctrl.signal).then((items) => ({ items, cursor: null }))
          : library.listItems({ ...JSON.parse(params), limit }, ctrl.signal).then((page) => ({ items: page.items, cursor: (page.has_more && page.next_cursor) || null }));
        void rows
          .catch(() => ({ items: [], cursor: null }))
          .then((r) => {
            if (!ctrl.signal.aborted) setFound({ key, ...r });
          });
      },
      q ? delay : 0,
    );
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [q, params, key, limit, delay, enabled]);

  const cursor = found?.key === key ? found.cursor : null;
  const more = useCallback(() => {
    const ctrl = request.current;
    if (!cursor || !ctrl) return;
    void library
      .listItems({ ...JSON.parse(params), limit, cursor }, ctrl.signal)
      .then((page) => {
        if (ctrl.signal.aborted) return;
        // Pressed twice, the second answer is for a page that is already there.
        setFound((cur) => (cur?.key === key && cur.cursor === cursor ? { key, items: [...cur.items, ...page.items], cursor: (page.has_more && page.next_cursor) || null } : cur));
      })
      .catch(() => {});
  }, [cursor, key, limit, params]);

  return { items: found?.items ?? null, settled: found?.key === key, more: cursor ? more : undefined };
}

/** The items matching `query`, or the latest ones without it; `null` until the first answer. */
export function useLibrarySearch(query: string, opts: { limit: number; delay: number; enabled?: boolean }) {
  return useLibraryItems(query, ALL, opts).items;
}
