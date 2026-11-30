import { AnimatePresence, motion } from "motion/react";
import { createContext, useCallback, useContext, useState, type ReactNode } from "react";
import { AlertIcon, CheckIcon } from "../../brand/Icons";
import { spring } from "../../lib/motion";

interface Toast {
  id: number;
  text: string;
  tone: Tone;
  onClick?: () => void;
  detail?: string;
}

type Tone = "ok" | "warn" | "error";
interface Options {
  onClick?: () => void;
  duration?: number;
  /** Follows the text and is never cut off, however long the text is. */
  detail?: string;
}

const Ctx = createContext<(text: string, tone?: Tone, options?: Options) => void>(() => {});

/** Small transient notifications (command feedback, background chats). */
export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const dismiss = useCallback((id: number) => setToasts((t) => t.filter((x) => x.id !== id)), []);
  const push = useCallback(
    (text: string, tone: Tone = "ok", { onClick, duration, detail }: Options = {}) => {
      const id = Date.now() + Math.random();
      setToasts((t) => [...t.slice(-3), { id, text, tone, onClick, detail }]);
      window.setTimeout(() => dismiss(id), duration ?? (tone === "error" ? 5000 : 2600));
    },
    [dismiss],
  );
  return (
    <Ctx.Provider value={push}>
      {children}
      <div className="toasts" role="status" aria-live="polite">
        <AnimatePresence initial={false}>
          {toasts.map((t) => (
            <motion.div
              key={t.id}
              layout
              className={`toast ${t.tone}`}
              initial={{ opacity: 0, y: -10, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: -6, scale: 0.98, transition: { duration: 0.14 } }}
              transition={spring}
            >
              {t.onClick ? (
                <button
                  type="button"
                  className="toast-action"
                  title={t.text}
                  onClick={() => {
                    t.onClick?.();
                    dismiss(t.id);
                  }}
                >
                  <ToastBody {...t} />
                </button>
              ) : (
                <ToastBody {...t} />
              )}
            </motion.div>
          ))}
        </AnimatePresence>
      </div>
    </Ctx.Provider>
  );
}

function ToastBody({ tone, text, detail }: { tone: Tone; text: string; detail?: string }) {
  return (
    <>
      {tone === "ok" ? <CheckIcon size={13} stroke={2.2} /> : <AlertIcon size={13} />}
      <span className="toast-text">{text}</span>
      {detail && <span className="toast-detail">— {detail}</span>}
    </>
  );
}

export const useToast = () => useContext(Ctx);
