import { useRef } from "react";
import type { KeyboardEvent } from "react";
import { errorText, projects } from "../api";
import type { Project } from "../api/types";
import { applyProjectOrder, mergeVisibleOrder, reorderProjectIds } from "./sidebarModel";

interface Options {
  projectItems: Project[];
  setProjectItems: (next: Project[]) => void;
  /** Ids of the project groups currently rendered in the By Project view, in display order. */
  visibleIds: string[];
  onError: (message: string) => void;
  /** Runs before a move starts, e.g. to pin group collapse state that depends on position. */
  onBeforeMove?: () => void;
}

const sameOrder = (a: Project[], b: Project[]) => a.length === b.length && a.every((p, i) => p.id === b[i].id);

/**
 * Project group reordering in the sidebar (#197), driven by motion's `Reorder.Group`.
 * `preview` applies each drag step locally (so siblings animate out of the way), `commit`
 * persists the final order on release, and a failed request rolls back to the pre-drag order.
 */
export function useProjectReorder({ projectItems, setProjectItems, visibleIds, onError, onBeforeMove }: Options) {
  const snapshot = useRef<Project[] | null>(null);
  const latest = useRef(projectItems);
  latest.current = projectItems;

  const persist = (before: Project[], after: Project[]) => {
    if (sameOrder(before, after)) return;
    projects.reorder(after.map((p) => p.id)).catch((e: unknown) => {
      setProjectItems(before);
      onError(errorText(e));
    });
  };

  /** Called when a drag starts: remembers the order to roll back to. */
  const begin = () => {
    onBeforeMove?.();
    snapshot.current = latest.current;
  };

  /** `Reorder.Group#onReorder`: the new order of the visible project ids. */
  const preview = (nextVisible: string[]) => {
    const next = applyProjectOrder(
      latest.current,
      mergeVisibleOrder(
        latest.current.map((p) => p.id),
        nextVisible,
      ),
    );
    if (!sameOrder(next, latest.current)) {
      latest.current = next;
      setProjectItems(next);
    }
  };

  /** Called when a drag ends: persists the order if it changed. */
  const commit = () => {
    const before = snapshot.current;
    snapshot.current = null;
    if (before) persist(before, latest.current);
  };

  /** Alt+↑ / Alt+↓ on a project header moves it one visible slot. */
  const onHeaderKeyDown = (projectId: string, e: KeyboardEvent<HTMLElement>) => {
    if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    const idx = visibleIds.indexOf(projectId);
    const neighbor = visibleIds[e.key === "ArrowUp" ? idx - 1 : idx + 1];
    if (idx < 0 || !neighbor) return;
    e.preventDefault();
    onBeforeMove?.();
    const before = latest.current;
    const ids = reorderProjectIds(
      before.map((p) => p.id),
      visibleIds,
      projectId,
      neighbor,
      e.key === "ArrowUp" ? "before" : "after",
    );
    if (!ids) return;
    const next = applyProjectOrder(before, ids);
    latest.current = next;
    setProjectItems(next);
    persist(before, next);
  };

  return { begin, preview, commit, onHeaderKeyDown };
}
