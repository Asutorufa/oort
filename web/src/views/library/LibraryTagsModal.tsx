import { AnimatePresence, motion } from "motion/react";
import { useRef, useState } from "react";
import { XIcon } from "../../brand/Icons";
import { Modal } from "../../components/common";
import { useT } from "../../i18n";
import { snappy } from "../../lib/motion";

const away = { opacity: 0, scale: 0.8 };

interface Props {
  initialTags: string[];
  onSave: (tags: string[]) => Promise<void> | void;
  onClose: () => void;
}

export function LibraryTagsModal({ initialTags, onSave, onClose }: Props) {
  const t = useT();
  const [draftTags, setDraftTags] = useState<string[]>(initialTags);
  const [tagDraftInput, setTagDraftInput] = useState("");
  const tagInputRef = useRef<HTMLInputElement>(null);

  /** The tags with those typed in the field, each once. */
  const withInput = () => {
    const next = [...draftTags];
    for (const tag of tagDraftInput.split(",").map((s) => s.trim())) {
      if (tag && !next.some((x) => x.toLowerCase() === tag.toLowerCase())) next.push(tag);
    }
    return next;
  };

  const submit = () => void onSave(withInput());

  return (
    <Modal title={t("lib.editTags")} size="sm" onClose={onClose}>
      <div className="lib-tags-modal-body">
        <div className="token-field" onClick={() => tagInputRef.current?.focus()}>
          <AnimatePresence initial={false} mode="popLayout">
            {draftTags.map((tag) => (
              <motion.span
                key={tag}
                layout="position"
                className="token"
                initial={away}
                animate={{ opacity: 1, scale: 1 }}
                exit={away}
                transition={snappy}
              >
                <span className="token-hash">#</span>
                <span className="token-text">{tag}</span>
                <button
                  type="button"
                  className="token-x"
                  aria-label={`${t("common.delete")} ${tag}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    setDraftTags((prev) => prev.filter((x) => x !== tag));
                  }}
                >
                  <XIcon size={10} />
                </button>
              </motion.span>
            ))}
          </AnimatePresence>
          <input
            ref={tagInputRef}
            autoFocus
            value={tagDraftInput}
            aria-label={t("lib.editTags")}
            placeholder={t("lib.addTagPlaceholder")}
            onChange={(e) => setTagDraftInput(e.target.value)}
            onKeyDown={(e) => {
              // Enter also picks the candidate of an input method.
              if (e.nativeEvent.isComposing) return;
              if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                e.preventDefault();
                submit();
                return;
              }
              if (e.key === "Enter" || e.key === ",") {
                e.preventDefault();
                setDraftTags(withInput());
                setTagDraftInput("");
                return;
              }
              if (e.key === "Backspace" && !tagDraftInput && draftTags.length > 0) {
                setDraftTags((prev) => prev.slice(0, -1));
              }
            }}
          />
        </div>
        <div className="modal-foot">
          <button type="button" className="btn" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="button" className="btn primary" onClick={submit}>
            {t("lib.save")}
          </button>
        </div>
      </div>
    </Modal>
  );
}
