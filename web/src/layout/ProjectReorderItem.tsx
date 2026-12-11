import { Reorder, useDragControls, useReducedMotion } from "motion/react";
import { useState } from "react";
import type { ReactNode } from "react";
import { GripIcon } from "../brand/Icons";

interface Props {
  projectId: string;
  label: string;
  onDragStart: () => void;
  onDragEnd: () => void;
  /** Renders the group section; `handle` is the drag grip to place in its header. */
  children: (handle: ReactNode) => ReactNode;
}

/**
 * One draggable project group in the sidebar's By Project view (#197). Dragging starts only from
 * the grip, so clicking the header still toggles the group and session rows stay clickable.
 */
export function ProjectReorderItem({ projectId, label, onDragStart, onDragEnd, children }: Props) {
  const controls = useDragControls();
  const reduced = useReducedMotion();
  const [dragging, setDragging] = useState(false);

  const handle = (
    <span
      className="conv-grip"
      aria-hidden="true"
      title={label}
      onPointerDown={(e) => {
        e.preventDefault();
        controls.start(e);
      }}
    >
      <GripIcon size={13} />
    </span>
  );

  return (
    <Reorder.Item
      as="div"
      value={projectId}
      className={`conv-reorder-item${dragging ? " is-dragging" : ""}`}
      dragListener={false}
      dragControls={controls}
      tabIndex={-1}
      layout="position"
      transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 520, damping: 40, mass: 0.6 }}
      whileDrag={reduced ? undefined : { scale: 1.02 }}
      onDragStart={() => {
        setDragging(true);
        onDragStart();
      }}
      onDragEnd={() => {
        setDragging(false);
        onDragEnd();
      }}
    >
      {children(handle)}
    </Reorder.Item>
  );
}
