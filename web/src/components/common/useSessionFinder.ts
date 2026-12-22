import { useEffect, useState } from "react";
import { sessions } from "../../api";
import type { SessionSummary } from "../../api/types";

/** Chats the server finds by title, id or workspace folder (debounced; none for an empty query). */
export function useSessionFinder(query: string): SessionSummary[] {
  const [found, setFound] = useState<SessionSummary[]>([]);
  useEffect(() => {
    if (!query) {
      setFound([]);
      return;
    }
    let live = true;
    const timer = window.setTimeout(() => {
      sessions.page({ q: query, limit: 20 }).then(
        (page) => {
          if (live) setFound(page.items);
        },
        () => {},
      );
    }, 180);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [query]);
  return found;
}
