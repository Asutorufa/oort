import { useCallback, useEffect, useRef, useState } from "react";
import { errorText } from "../api";
import { pagesStill } from "../lib/glide";
import { reuseUnchanged } from "../lib/structuralShare";

export interface Resource<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  reload: () => Promise<void>;
}

/** Loads `fetcher()` on mount (and every `pollMs` if given); `reload` refetches on demand. */
export function useResource<T>(fetcher: () => Promise<T>, pollMs?: number): Resource<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const fetchRef = useRef(fetcher);
  fetchRef.current = fetcher;

  // Requests can overlap; an older answer must not replace a newer one.
  const sent = useRef(0);
  const applied = useRef(0);
  const reload = useCallback(async () => {
    const seq = ++sent.current;
    try {
      const next = await fetchRef.current();
      // News of what is already shown can wait for a page that slides.
      if (applied.current > 0) await pagesStill();
      if (seq < applied.current) return;
      applied.current = seq;
      setData((prev) => reuseUnchanged(prev, next));
      setError((prev) => (prev === null ? prev : null));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setLoading((prev) => (prev ? false : prev));
    }
  }, []);

  useEffect(() => {
    reload();
    if (!pollMs) return;
    const t = window.setInterval(reload, pollMs);
    return () => window.clearInterval(t);
  }, [reload, pollMs]);

  return { data, error, loading, reload };
}
