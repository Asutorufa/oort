import { useRef, useState } from "react";
import type { DragEvent, KeyboardEvent } from "react";
import { errorText, projects } from "../api";
import type { Project } from "../api/types";
import { applyProjectOrder, reorderProjectIds, type DropPosition } from "./sidebarModel";

interface Options {
  projectItems: Project[];
  setProjectItems: (next: Project[]) => void;
  /** Ids of the project groups currently rendered in the By Project view, in display order. */
  visibleIds: string[];
  onError: (message: string) => void;
}

export interface DropTarget {
  id: string;
  position: DropPosition;
}

/**
 * Drag-and-drop (and Alt+Arrow keyboard) reordering of project groups in the sidebar (#197).
 * Applies the new order optimistically, persists it via `projects.reorder`, and rolls back on failure.
 */
export function useProjectReorder({ projectItems, setProjectItems, visibleIds, onError }: Options) {
  const dragId = useRef<string | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null);

  const reset = () => {
    dragId.current = null;
    setDragging(null);
    setDropTarget(null);
  };

  const commit = (draggedId: string, targetId: string, position: DropPosition) => {
    const allIds = projectItems.map((p) => p.id);
    const nextIds = reorderProjectIds(allIds, visibleIds, draggedId, targetId, position);
    if (!nextIds) return;
    const snapshot = projectItems;
    setProjectItems(applyProjectOrder(projectItems, nextIds));
    projects.reorder(nextIds).catch((e: unknown) => {
      setProjectItems(snapshot);
      onError(errorText(e));
    });
  };

  /** Props for the draggable project group header. */
  const handleProps = (projectId: string) => ({
    draggable: true,
    onDragStart: (e: DragEvent<HTMLElement>) => {
      dragId.current = projectId;
      setDragging(projectId);
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", projectId);
    },
    onDragEnd: reset,
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
      if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
      const idx = visibleIds.indexOf(projectId);
      const neighbor = visibleIds[e.key === "ArrowUp" ? idx - 1 : idx + 1];
      if (idx < 0 || !neighbor) return;
      e.preventDefault();
      commit(projectId, neighbor, e.key === "ArrowUp" ? "before" : "after");
    },
  });

  /** Props for the project group section acting as a drop target. */
  const targetProps = (projectId: string) => ({
    onDragOver: (e: DragEvent<HTMLElement>) => {
      const from = dragId.current;
      if (!from) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      if (from === projectId) {
        setDropTarget(null);
        return;
      }
      const rect = e.currentTarget.getBoundingClientRect();
      const position: DropPosition = e.clientY < rect.top + rect.height / 2 ? "before" : "after";
      setDropTarget((prev) => (prev?.id === projectId && prev.position === position ? prev : { id: projectId, position }));
    },
    onDragLeave: (e: DragEvent<HTMLElement>) => {
      if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
      setDropTarget((prev) => (prev?.id === projectId ? null : prev));
    },
    onDrop: (e: DragEvent<HTMLElement>) => {
      const from = dragId.current;
      if (!from) return;
      e.preventDefault();
      const rect = e.currentTarget.getBoundingClientRect();
      const position: DropPosition = e.clientY < rect.top + rect.height / 2 ? "before" : "after";
      reset();
      commit(from, projectId, position);
    },
  });

  return { dragging, dropTarget, handleProps, targetProps };
}
