import { useRef, useState } from "react";
import { XIcon } from "../../brand/Icons";
import { Modal } from "../../components/common";
import { useT } from "../../i18n";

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

  const commitDraftTag = () => {
    const parts = tagDraftInput
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (parts.length === 0) return;
    setDraftTags((prev) => {
      const next = [...prev];
      for (const p of parts) {
        if (!next.some((x) => x.toLowerCase() === p.toLowerCase())) next.push(p);
      }
      return next;
    });
    setTagDraftInput("");
  };

  const submit = () => {
    const extra = tagDraftInput
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const merged = [...draftTags];
    for (const p of extra) {
      if (!merged.some((x) => x.toLowerCase() === p.toLowerCase())) merged.push(p);
    }
    void onSave(merged);
  };

  return (
    <Modal title={t("lib.editTags")} size="sm" onClose={onClose}>
      <div className="lib-tags-modal-body">
        <div className="lib-tags-field" onClick={() => tagInputRef.current?.focus()}>
          {draftTags.map((tag) => (
            <span key={tag} className="lib-tag-chip removable">
              <span className="lib-tag-hash">#</span>
              <span>{tag}</span>
              <button
                type="button"
                aria-label={t("common.delete")}
                onClick={(e) => {
                  e.stopPropagation();
                  setDraftTags((prev) => prev.filter((x) => x !== tag));
                }}
              >
                <XIcon size={10} />
              </button>
            </span>
          ))}
          <input
            ref={tagInputRef}
            autoFocus
            className="lib-tags-inline-input"
            value={tagDraftInput}
            placeholder={t("lib.addTagPlaceholder")}
            onChange={(e) => setTagDraftInput(e.target.value)}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                e.preventDefault();
                submit();
                return;
              }
              if (e.key === "Enter" || e.key === ",") {
                e.preventDefault();
                commitDraftTag();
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
