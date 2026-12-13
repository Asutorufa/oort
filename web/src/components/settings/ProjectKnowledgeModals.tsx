/** Note editor and chunk preview dialogs of a project's knowledge base (#109). */
import { useEffect, useState } from "react";
import { errorText } from "../../api";
import { projectDocs, type ProjectDocChunk, type ProjectDocument } from "../../api/projectDocs";
import { useT } from "../../i18n";
import { ErrorBar, Modal } from "../common";
import { Field } from "../forms";

export function KnowledgeNoteModal({
  projectId,
  onClose,
  onSaved,
}: {
  projectId: string;
  onClose: () => void;
  onSaved: () => void;
}) {
  const t = useT();
  const [title, setTitle] = useState("");
  const [content, setContent] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await projectDocs.addNote(projectId, title.trim(), content);
      onSaved();
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal title={t("knowledge.noteTitle")} size="lg" onClose={onClose}>
      <div className="kb-note">
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        <Field label={t("knowledge.noteName")}>
          <input
            type="text"
            value={title}
            autoFocus
            placeholder={t("knowledge.noteNamePlaceholder")}
            onChange={(e) => setTitle(e.target.value)}
          />
        </Field>
        <Field label={t("knowledge.noteBody")}>
          <textarea
            className="kb-note-body"
            value={content}
            rows={14}
            placeholder={t("knowledge.noteBodyPlaceholder")}
            onChange={(e) => setContent(e.target.value)}
          />
        </Field>
        <div className="row actions">
          <span className="spacer" />
          <button type="button" className="ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className="primary"
            disabled={saving || !title.trim() || !content.trim()}
            onClick={() => void save()}
          >
            {t("knowledge.noteSave")}
          </button>
        </div>
      </div>
    </Modal>
  );
}

const PAGE = 20;

export function KnowledgePreviewModal({
  projectId,
  doc,
  onClose,
}: {
  projectId: string;
  doc: ProjectDocument;
  onClose: () => void;
}) {
  const t = useT();
  const [chunks, setChunks] = useState<ProjectDocChunk[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = async (start: number) => {
    setLoading(true);
    try {
      const page = await projectDocs.chunks(projectId, doc.id, start, PAGE);
      setChunks((prev) => (start === 0 ? page.chunks : [...prev, ...page.chunks]));
      setError(null);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load(0);
  }, [projectId, doc.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const more = chunks.length < doc.chunk_count;
  return (
    <Modal
      title={t("knowledge.previewTitle", { name: doc.filename })}
      subtitle={doc.title !== doc.filename ? doc.title : undefined}
      size="lg"
      onClose={onClose}
    >
      <div className="kb-preview">
        <ErrorBar error={error} />
        {chunks.map((c) => (
          <section key={c.chunk_index} className="kb-preview-chunk">
            <div className="kb-preview-head">
              <span className="kb-mono kb-accent">{c.locator}</span>
              <span className="kb-mono kb-muted">
                {t("knowledge.chunkMeta", { index: c.chunk_index, tokens: c.token_estimate })}
              </span>
            </div>
            <pre className="kb-preview-text">{c.content}</pre>
          </section>
        ))}
        {more && (
          <button
            type="button"
            className="ghost kb-preview-more"
            disabled={loading}
            onClick={() => void load(chunks.length)}
          >
            {t("knowledge.previewMore")}
          </button>
        )}
      </div>
    </Modal>
  );
}
