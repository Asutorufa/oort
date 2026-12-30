// On-demand source loader and per-session cache for inline canvas versions whose defining
// messages sit outside the loaded chat history window.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, sessions } from "../../api";

export interface CanvasContentLoader {
  cache: ReadonlyMap<string, string>;
  errors: ReadonlyMap<string, string>;
  ensure: (canvasId: string, version: number, callId: string, force?: boolean) => void;
}

export function useCanvasContent(sessionId: string): CanvasContentLoader {
  const [cache, setCache] = useState<Map<string, string>>(() => new Map());
  const [errors, setErrors] = useState<Map<string, string>>(() => new Map());

  const cacheRef = useRef(cache);
  cacheRef.current = cache;
  const errorsRef = useRef(errors);
  errorsRef.current = errors;
  const inFlightRef = useRef<Set<string>>(new Set());
  const genRef = useRef(0);

  useEffect(() => {
    genRef.current += 1;
    inFlightRef.current = new Set();
    setCache(new Map());
    setErrors(new Map());
  }, [sessionId]);

  const ensure = useCallback(
    (canvasId: string, version: number, callId: string, force = false) => {
      if (!sessionId || !canvasId || !callId) return;
      if (!force && (cacheRef.current.has(callId) || inFlightRef.current.has(callId) || errorsRef.current.has(callId))) {
        return;
      }
      const gen = genRef.current;
      inFlightRef.current.add(callId);
      if (errorsRef.current.has(callId)) {
        setErrors((prev) => {
          if (!prev.has(callId)) return prev;
          const next = new Map(prev);
          next.delete(callId);
          return next;
        });
      }
      void sessions
        .canvasContent(sessionId, canvasId, version)
        .then((res) => {
          if (genRef.current !== gen) return;
          inFlightRef.current.delete(callId);
          setCache((prev) => {
            if (prev.get(callId) === res.content) return prev;
            const next = new Map(prev);
            next.set(callId, res.content);
            return next;
          });
        })
        .catch((e) => {
          if (genRef.current !== gen) return;
          inFlightRef.current.delete(callId);
          const msg = errorText(e);
          setErrors((prev) => {
            const next = new Map(prev);
            next.set(callId, msg);
            return next;
          });
        });
    },
    [sessionId],
  );

  return useMemo(() => ({ cache, errors, ensure }), [cache, errors, ensure]);
}
