import { AnimatePresence, motion } from "motion/react";
import type { ReactNode } from "react";
import { snappy } from "../../lib/motion";

const away = { opacity: 0, scale: 0.5 };

/** The icon of a button that changes with what it stands for: the old one shrinks as the new one (`id`) grows in its place. */
export function IconSwap({ id, children }: { id: string; children: ReactNode }) {
  return (
    <span className="icon-swap">
      <AnimatePresence initial={false}>
        <motion.span key={id} initial={away} animate={{ opacity: 1, scale: 1 }} exit={away} transition={snappy}>
          {children}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}
