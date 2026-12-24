/**
 * Projects → Knowledge base (#109): upload reference documents once per project, watch them
 * index, try FTS5 queries, preview the indexed chunks and remove documents.
 */
import { AnimatePresence } from "motion/react";
import { useCallback, useEffect, useRef, useState, type DragEvent } from "react";
import { errorText } from "../../api";
import {
  highlightRuns,
  looksLikeSecret,
  PROJECT_DOCS_CHANGED,
  projectDocs,
  type ProjectDocSearchHit,
  type ProjectDocument,
  type ProjectDocumentList,
} from "../../api/projectDocs";
import { EditNoteIcon, SearchIcon, UploadIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { formatBytes } from "../../lib/toolSummary";
import { ConfirmModal, ErrorBar } from "../common";
import { useToast } from "../common/Toast";
import { KnowledgeNoteModal, KnowledgePreviewModal } from "./ProjectKnowledgeModals";

const POLL_MS = 1500;

const KIND_LABEL: Record<string, string> = {
  pdf: "PDF",
  markdown: "Markdown",
  html: "HTML",
  text: "Text",
  note: "Note",
};

/** The last known counts, so a project seen before has its number from the first drawing. */
const docCounts = new Map<string, number>();

/** Number of documents in a project, for the tab label (refreshes on changes); null until known. */
export function useProjectDocCount(projectId: string | null): number | null {
  const [fetched, setFetched] = useState<{ projectId: string; count: number | null } | null>(null);
  useEffect(() => {
    if (!projectId) return;
    let active = true;
    const arrived = (count: number | null) => {
      if (count == null) docCounts.delete(projectId);
      else docCounts.set(projectId, count);
      if (active) setFetched({ projectId, count });
    };
    const load = () =>
      projectDocs
        .list(projectId)
        .then((l) => arrived(l.documents.length))
        .catch(() => arrived(null));
    void load();
    window.addEventListener(PROJECT_DOCS_CHANGED, load);
    return () => {
      active = false;
      window.removeEventListener(PROJECT_DOCS_CHANGED, load);
    };
  }, [projectId]);
  if (!projectId) return null;
  // Never the number of the project shown before.
  return fetched?.projectId === projectId ? fetched.count : (docCounts.get(projectId) ?? null);
}

export function ProjectKnowledgeCard({ projectId }: { projectId: string }) {
  const t = useT();
  const toast = useToast();
  const [list, setList] = useState<ProjectDocumentList | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [secretFiles, setSecretFiles] = useState<File[] | null>(null);
  const [noteOpen, setNoteOpen] = useState(false);
  const [preview, setPreview] = useState<ProjectDocument | null>(null);
  const [toDelete, setToDelete] = useState<ProjectDocument | null>(null);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<ProjectDocSearchHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);

  const reload = useCallback(async () => {
    try {
      setList(await projectDocs.list(projectId));
      setError(null);
    } catch (e) {
      setError(errorText(e));
    }
  }, [projectId]);

  useEffect(() => {
    setList(null);
    setHits(null);
    setQuery("");
    void reload();
  }, [reload]);

  // Poll while something is indexing.
  const indexing = list?.documents.some((d) => d.status === "indexing") ?? false;
  useEffect(() => {
    if (!indexing) return;
    const id = window.setInterval(() => void reload(), POLL_MS);
    return () => window.clearInterval(id);
  }, [indexing, reload]);

  const send = async (files: File[], allowSecrets = false) => {
    if (files.length === 0) return;
    if (!allowSecrets && files.some((f) => looksLikeSecret(f.name))) {
      setSecretFiles(files);
      return;
    }
    setUploading(true);
    try {
      const res = await projectDocs.upload(projectId, files, { allowSecrets });
      if (res.documents.length > 0) toast(t("knowledge.uploaded", { count: res.documents.length }));
      if (res.duplicates.length > 0) {
        toast(t("knowledge.duplicate", { names: res.duplicates.map((d) => d.filename).join(", ") }), "warn");
      }
      await reload();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setUploading(false);
    }
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    setDragging(false);
    void send([...e.dataTransfer.files]);
  };

  const runSearch = async () => {
    const q = query.trim();
    if (!q) {
      setHits(null);
      return;
    }
    setSearching(true);
    try {
      setHits((await projectDocs.search(projectId, q, { limit: 8 })).hits);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSearching(false);
    }
  };

  const remove = async (doc: ProjectDocument) => {
    setToDelete(null);
    try {
      await projectDocs.remove(projectId, doc.id);
      if (doc.status !== "indexing") toast(t("knowledge.deleted"));
      setHits((prev) => prev?.filter((h) => h.document_id !== doc.id) ?? null);
      await reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const docs = list?.documents ?? [];
  const maxDoc = list ? formatBytes(list.limits.max_document_bytes) : "25 MB";

  return (
    <section className="proj-card kb-card">
      <div className="proj-card-head">
        <div className="min-w-0">
          <h2>{t("knowledge.title")}</h2>
          <p className="proj-card-desc">{t("knowledge.desc")}</p>
        </div>
        <div className="kb-actions">
          <button type="button" className="ghost kb-btn" onClick={() => setNoteOpen(true)}>
            <EditNoteIcon size={14} />
            {t("knowledge.newNote")}
          </button>
          <button
            type="button"
            className="primary kb-btn"
            disabled={uploading}
            onClick={() => fileInput.current?.click()}
          >
            <UploadIcon size={14} />
            {t("knowledge.upload")}
          </button>
          <input
            ref={fileInput}
            type="file"
            multiple
            hidden
            onChange={(e) => {
              const files = [...(e.target.files ?? [])];
              e.target.value = "";
              void send(files);
            }}
          />
        </div>
      </div>

      {list && (
        <div className="kb-usage kb-mono kb-muted">
          {t("knowledge.usage", {
            used: formatBytes(list.usage.bytes),
            max: formatBytes(list.limits.max_project_bytes),
            chunks: list.usage.chunks,
          })}
        </div>
      )}

      <ErrorBar error={error} onDismiss={() => setError(null)} />

      <div
        className={`kb-drop ${dragging ? "dragging" : ""}`}
        role="button"
        tabIndex={0}
        onClick={() => fileInput.current?.click()}
        onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && fileInput.current?.click()}
        onDragOver={(e) => {
          e.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={onDrop}
      >
        <span className="kb-drop-icon">
          <UploadIcon size={16} />
        </span>
        <div className="kb-drop-text">
          <span className="kb-drop-title">
            {dragging ? t("knowledge.dropActive") : t("knowledge.dropTitle", { max: maxDoc })}
          </span>
          <span className="kb-drop-hint">{t("knowledge.dropHint")}</span>
        </div>
        <span className="kb-mono kb-muted kb-drop-tag">{t("knowledge.tokenizer")}</span>
      </div>

      <div className="kb-search">
        <form
          className="kb-search-row"
          onSubmit={(e) => {
            e.preventDefault();
            void runSearch();
          }}
        >
          <div className="kb-search-input">
            <SearchIcon size={14} />
            <input
              type="text"
              value={query}
              aria-label={t("knowledge.searchLabel")}
              placeholder={t("knowledge.searchPlaceholder")}
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>
          <button type="submit" className="ghost kb-btn" disabled={searching || !query.trim()}>
            {t("knowledge.testSearch")}
          </button>
        </form>
        {hits && hits.length === 0 && <div className="kb-hit kb-muted">{t("knowledge.noHits")}</div>}
        {hits?.map((h) => (
          <div key={`${h.document_id}:${h.chunk_index}`} className="kb-hit">
            <div className="kb-hit-head">
              <span className="kb-mono kb-accent">
                {t("knowledge.hitLocation", { file: h.filename, locator: h.locator, index: h.chunk_index })}
              </span>
              <span className="kb-mono kb-ok">{t("knowledge.score", { score: h.score.toFixed(2) })}</span>
            </div>
            <p className="kb-hit-snippet">
              {highlightRuns(h.snippet, h.highlights).map((r, i) =>
                r.hit ? <mark key={i}>{r.text}</mark> : <span key={i}>{r.text}</span>,
              )}
            </p>
          </div>
        ))}
      </div>

      <div className="kb-list">
        {list && docs.length === 0 && <div className="kb-empty">{t("knowledge.empty")}</div>}
        {docs.map((d) => (
          <DocRow
            key={d.id}
            doc={d}
            onPreview={() => setPreview(d)}
            onDelete={() => (d.status === "indexing" ? void remove(d) : setToDelete(d))}
          />
        ))}
      </div>

      <AnimatePresence>
        {noteOpen && <KnowledgeNoteModal projectId={projectId} onClose={() => setNoteOpen(false)} onSaved={() => void reload()} />}
        {preview && <KnowledgePreviewModal projectId={projectId} doc={preview} onClose={() => setPreview(null)} />}
        {toDelete && (
          <ConfirmModal
            title={t("knowledge.deleteTitle")}
            body={t("knowledge.deleteBody", { name: toDelete.filename })}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            onClose={() => setToDelete(null)}
            onConfirm={() => void remove(toDelete)}
          />
        )}
        {secretFiles && (
          <ConfirmModal
            title={t("knowledge.secretTitle")}
            body={t("knowledge.secretBody", {
              names: secretFiles.filter((f) => looksLikeSecret(f.name)).map((f) => f.name).join(", "),
            })}
            confirmLabel={t("knowledge.secretConfirm")}
            cancelLabel={t("common.cancel")}
            onClose={() => setSecretFiles(null)}
            onConfirm={() => {
              const files = secretFiles;
              setSecretFiles(null);
              void send(files, true);
            }}
          />
        )}
      </AnimatePresence>
    </section>
  );
}

function DocRow({ doc, onPreview, onDelete }: { doc: ProjectDocument; onPreview: () => void; onDelete: () => void }) {
  const t = useT();
  const kind = KIND_LABEL[doc.kind] ?? doc.kind;
  const size = formatBytes(doc.size_bytes);
  return (
    <div className={`kb-row ${doc.status}`}>
      <div className="min-w-0 kb-row-main">
        <div className="kb-row-title">
          <span className="kb-row-name" title={doc.title !== doc.filename ? doc.title : undefined}>
            {doc.filename}
          </span>
          <span className={`kb-status ${doc.status}`}>
            {doc.status === "ready"
              ? t("knowledge.statusReady")
              : doc.status === "indexing"
                ? t("knowledge.statusIndexing")
                : t("knowledge.statusError")}
          </span>
        </div>
        {doc.status === "error" ? (
          <div className="kb-row-error">{doc.error_message}</div>
        ) : (
          <div className="kb-mono kb-muted kb-row-meta">
            {doc.status === "indexing"
              ? t("knowledge.metaIndexing", { kind, size })
              : `${t("knowledge.meta", { kind, size, chunks: doc.chunk_count })} · sha256:${doc.sha256.slice(0, 4)}…`}
          </div>
        )}
      </div>
      <div className="kb-row-actions">
        {doc.status === "ready" && (
          <button type="button" className="kb-btn-sm" onClick={onPreview}>
            {t("knowledge.preview")}
          </button>
        )}
        <button type="button" className={`kb-btn-sm ${doc.status === "indexing" ? "" : "danger"}`} onClick={onDelete}>
          {doc.status === "indexing" ? t("knowledge.cancel") : t("knowledge.delete")}
        </button>
      </div>
    </div>
  );
}
