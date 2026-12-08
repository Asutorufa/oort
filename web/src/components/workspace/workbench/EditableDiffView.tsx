import { useEffect, useState } from "react";
import { workspaceWorkbench, type DiffHunk, type GitDiffResponse } from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { CodeEditor } from "./CodeEditor";
import { buildSplitRows, formatInlineReviewPrompt } from "./diffUtils";

interface EditableDiffViewProps {
  sessionId: string;
  root: string;
  path: string;
  staged: boolean;
  readOnly: boolean;
  diff: GitDiffResponse | null;
  loading: boolean;
  onRefresh: () => void;
  onSendReviewComment?: (prompt: string) => void;
  onError: (msg: string) => void;
}

export function EditableDiffView({
  sessionId,
  root,
  path,
  staged,
  readOnly,
  diff,
  loading,
  onRefresh,
  onSendReviewComment,
  onError,
}: EditableDiffViewProps) {
  const t = useT();
  const [viewMode, setViewMode] = useState<"unified" | "split">("unified");
  const [editable, setEditable] = useState(false);
  const [editContent, setEditContent] = useState("");
  const [editEtag, setEditEtag] = useState("");
  const [editDirty, setEditDirty] = useState(false);
  const [savingEdit, setSavingEdit] = useState(false);
  const [commentHunkIdx, setCommentHunkIdx] = useState<number | null>(null);
  const [commentText, setCommentText] = useState("");

  useEffect(() => {
    setEditable(false);
    setEditDirty(false);
    setCommentHunkIdx(null);
    setCommentText("");
  }, [path, root, staged]);

  const toggleEditable = async () => {
    if (editable) {
      setEditable(false);
      return;
    }
    try {
      const res = await workspaceWorkbench.readFile(sessionId, path, root || undefined);
      setEditContent(res.content);
      setEditEtag(res.etag);
      setEditDirty(false);
      setEditable(true);
    } catch (e) {
      onError(errorText(e));
    }
  };

  const saveEditable = async () => {
    setSavingEdit(true);
    try {
      const res = await workspaceWorkbench.writeFile(sessionId, {
        root: root || undefined,
        path,
        content: editContent,
        expected_etag: editEtag || undefined,
      });
      setEditEtag(res.etag);
      setEditDirty(false);
      onRefresh();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setSavingEdit(false);
    }
  };

  const stageHunk = async (hunk: DiffHunk) => {
    try {
      await workspaceWorkbench.gitStage(sessionId, { root: root || undefined, patch: hunk.patch });
      onRefresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const unstageHunk = async (hunk: DiffHunk) => {
    try {
      await workspaceWorkbench.gitUnstage(sessionId, { root: root || undefined, patch: hunk.patch });
      onRefresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const discardHunk = async (hunk: DiffHunk) => {
    if (!window.confirm(t("wb.confirmDiscardHunk"))) return;
    try {
      await workspaceWorkbench.gitDiscard(sessionId, { root: root || undefined, patch: hunk.patch });
      onRefresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const sendComment = (hunk: DiffHunk) => {
    if (!commentText.trim() || !onSendReviewComment) return;
    const prompt = formatInlineReviewPrompt(path, hunk, commentText, root || undefined);
    onSendReviewComment(prompt);
    setCommentHunkIdx(null);
    setCommentText("");
  };

  return (
    <div className="wb-diff-pane">
      <div className="wb-diff-bar">
        <span className="wb-diff-title mono">
          {path} · {staged ? t("wb.stagedDiff") : t("wb.workingTree")}
        </span>
        <div className="wb-diff-controls">
          {!editable && (
            <div className="wb-seg">
              <button
                type="button"
                className={viewMode === "unified" ? "active" : ""}
                onClick={() => setViewMode("unified")}
              >
                {t("wb.unified")}
              </button>
              <button
                type="button"
                className={viewMode === "split" ? "active" : ""}
                onClick={() => setViewMode("split")}
              >
                {t("wb.split")}
              </button>
            </div>
          )}
          {!readOnly && !staged && (
            <button
              type="button"
              className={`wb-btn-outline ${editable ? "active" : ""}`}
              onClick={() => void toggleEditable()}
            >
              {t("wb.editable")}
            </button>
          )}
          {editable && editDirty && (
            <button
              type="button"
              className="wb-btn-primary"
              disabled={savingEdit}
              onClick={() => void saveEditable()}
            >
              {savingEdit ? t("wb.saving") : t("wb.save")}
            </button>
          )}
        </div>
      </div>

      {editable ? (
        <div className="wb-editor-body">
          <CodeEditor
            path={path}
            value={editContent}
            readOnly={readOnly}
            onChange={(next) => {
              setEditContent(next);
              setEditDirty(true);
            }}
            onSave={() => void saveEditable()}
          />
        </div>
      ) : loading ? (
        <div className="wb-editor-empty">…</div>
      ) : !diff || diff.hunks.length === 0 ? (
        <div className="wb-editor-empty">{t("wb.noChanges")}</div>
      ) : (
        <div className="wb-diff-scroll">
          {diff.hunks.map((hunk) => {
            const start = hunk.new_start || hunk.old_start;
            const end = start + Math.max(hunk.new_count, 1) - 1;
            const range = start === end ? `L${start}` : `L${start}–L${end}`;
            return (
              <div key={hunk.index} className="wb-hunk">
                <div className="wb-hunk-head">
                  <span className="wb-hunk-hdr mono">{hunk.header}</span>
                  <div className="wb-hunk-actions">
                    {onSendReviewComment && (
                      <button
                        type="button"
                        className="wb-btn-outline"
                        onClick={() => setCommentHunkIdx(commentHunkIdx === hunk.index ? null : hunk.index)}
                      >
                        {t("wb.commentHunk")}
                      </button>
                    )}
                    {!readOnly &&
                      (staged ? (
                        <button
                          type="button"
                          className="wb-btn-soft"
                          onClick={() => void unstageHunk(hunk)}
                        >
                          {t("wb.unstageHunk")}
                        </button>
                      ) : (
                        <>
                          <button
                            type="button"
                            className="wb-btn-soft"
                            onClick={() => void stageHunk(hunk)}
                          >
                            {t("wb.stageHunk")}
                          </button>
                          <button
                            type="button"
                            className="wb-btn-danger"
                            onClick={() => void discardHunk(hunk)}
                          >
                            {t("wb.discardHunk")}
                          </button>
                        </>
                      ))}
                  </div>
                </div>

                {viewMode === "unified" ? (
                  <div className="wb-diff-lines mono">
                    {hunk.lines.map((line, i) => (
                      <div key={i} className={`wb-dline ${line.kind}`}>
                        <span className="wb-dln">{line.old_line ?? ""}</span>
                        <span className="wb-dln">{line.new_line ?? ""}</span>
                        <span className="wb-dsig">
                          {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
                        </span>
                        <span className="wb-dtxt">{line.text || " "}</span>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="wb-split-lines mono">
                    {buildSplitRows(hunk.lines).map((row, i) => (
                      <div key={i} className="wb-split-row">
                        <div className={`wb-split-cell ${row.left?.kind ?? "empty"}`}>
                          <span className="wb-dln">{row.left?.old_line ?? ""}</span>
                          <span className="wb-dtxt">{row.left?.text ?? ""}</span>
                        </div>
                        <div className={`wb-split-cell ${row.right?.kind ?? "empty"}`}>
                          <span className="wb-dln">{row.right?.new_line ?? ""}</span>
                          <span className="wb-dtxt">{row.right?.text ?? ""}</span>
                        </div>
                      </div>
                    ))}
                  </div>
                )}

                {commentHunkIdx === hunk.index && (
                  <div className="wb-inline-comment">
                    <div className="wb-inline-comment-head">
                      <span>{t("wb.inlineCommentTitle", { range })}</span>
                      <span className="mono">Hunk #{hunk.index + 1}</span>
                    </div>
                    <input
                      type="text"
                      autoFocus
                      value={commentText}
                      onChange={(e) => setCommentText(e.target.value)}
                      placeholder={t("wb.inlineCommentPlaceholder")}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") sendComment(hunk);
                        if (e.key === "Escape") setCommentHunkIdx(null);
                      }}
                    />
                    <div className="wb-inline-comment-foot">
                      <button
                        type="button"
                        className="wb-btn-primary"
                        disabled={!commentText.trim()}
                        onClick={() => sendComment(hunk)}
                      >
                        {t("wb.sendToAgent")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
