import { useEffect, useRef, type RefObject } from "react";
import { sessions } from "../api";
import type { SessionDetail } from "../api/types";
import { useResource } from "./useResource";

/**
 * The complete snapshot, for views that list the whole history while the chat holds only a
 * window of it. Fetched on mount (or taken from `first`, asked for just before) and again when the
 * history grows or is compacted.
 */
export function useFullDetail(detail: SessionDetail, first?: RefObject<Promise<SessionDetail> | null>) {
  const full = useResource(() => {
    const asked = first?.current;
    if (first) first.current = null;
    return asked ?? sessions.get(detail.id);
  });
  const { reload } = full;
  const version = `${detail.history.total_count}:${detail.checkpoints.length}`;
  const loaded = useRef(version);
  useEffect(() => {
    if (loaded.current === version) return;
    loaded.current = version;
    void reload();
  }, [version, reload]);
  return full;
}
