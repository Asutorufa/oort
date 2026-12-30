import { useEffect, useState } from "react";
import { library, type LibraryItemSummary } from "../../api";

/** The items matching `query`, or the latest ones without it; `null` until the first answer. */
export function useLibrarySearch(query: string, { limit, delay, enabled = true }: { limit: number; delay: number; enabled?: boolean }) {
  const [items, setItems] = useState<LibraryItemSummary[] | null>(null);
  const q = query.trim();

  useEffect(() => {
    if (!enabled) return;
    const ctrl = new AbortController();
    const timer = window.setTimeout(
      () => {
        const rows = q
          ? library.searchItems({ q, limit }, ctrl.signal)
          : library.listItems({ limit }, ctrl.signal).then((page) => page.items);
        void rows.catch(() => []).then((found) => {
          if (!ctrl.signal.aborted) setItems(found);
        });
      },
      q ? delay : 0,
    );
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [q, limit, delay, enabled]);

  return items;
}
