import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, library, type LibraryItemDetail } from "../../api";

/** Only what was typed since the last save: the rest may have changed elsewhere meanwhile. */
interface Edit {
  title?: string;
  content?: string;
}

const AUTOSAVE_MS = 800;

/**
 * The title and text of the open item as they are typed, saved a moment after typing stops. Saves go
 * one after the other, so a slow one never lands on top of a newer one, and what could not be saved
 * is kept for the next try. Changes from elsewhere show at once, except in a field still being edited.
 */
export function useItemDraft(
  item: LibraryItemDetail,
  onUpdated: (detail: LibraryItemDetail) => void,
  onError: (message: string) => void,
) {
  const [title, setTitle] = useState(item.title);
  const [content, setContent] = useState(item.content);
  const [status, setStatus] = useState<"idle" | "saving" | "saved">("idle");
  const pending = useRef<Edit | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const saving = useRef<Promise<boolean>>(Promise.resolve(true));
  const synced = useRef({ title: item.title, content: item.content, at: item.updated_at });
  const mounted = useRef(true);
  const callbacks = useRef({ onUpdated, onError });
  callbacks.current = { onUpdated, onError };
  const id = item.id;

  /** Saves what is pending; false when that failed. */
  const flush = useCallback((): Promise<boolean> => {
    window.clearTimeout(timer.current);
    saving.current = saving.current.then(async () => {
      const edit = pending.current;
      pending.current = null;
      const body: Edit = { ...edit, title: edit?.title?.trim() || undefined };
      if (body.title === undefined && body.content === undefined) {
        if (edit && mounted.current) setStatus("idle");
        return true;
      }
      try {
        const updated = await library.updateItem(id, body);
        if (mounted.current) {
          synced.current = { title: updated.title, content: updated.content, at: updated.updated_at };
          if (!pending.current) setStatus("saved");
          callbacks.current.onUpdated(updated);
        }
        return true;
      } catch (e) {
        // What was typed during the request is newer. (The compiler still sees the null from above.)
        pending.current = { ...edit, ...(pending.current as Edit | null) };
        if (mounted.current) setStatus("idle");
        callbacks.current.onError(errorText(e));
        return false;
      }
    });
    return saving.current;
  }, [id]);

  const edit = useCallback(
    (change: Edit) => {
      if (change.title !== undefined) setTitle(change.title);
      if (change.content !== undefined) setContent(change.content);
      pending.current = { ...pending.current, ...change };
      setStatus("saving");
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => void flush(), AUTOSAVE_MS);
    },
    [flush],
  );

  /** Forgets what is pending: the item is gone, or was put back to an older version. */
  const discard = useCallback(() => {
    window.clearTimeout(timer.current);
    pending.current = null;
    setStatus("idle");
  }, []);

  /** An item cannot be without a title: leaving the field empty brings the last one back. */
  const settleTitle = useCallback(() => setTitle((cur) => (cur.trim() ? cur : synced.current.title)), []);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (pending.current) void flush();
    };
  }, [flush]);

  useEffect(() => {
    const prev = synced.current;
    // An answer that was overtaken by a later save.
    if (item.updated_at < prev.at) return;
    synced.current = { title: item.title, content: item.content, at: item.updated_at };
    if (item.title !== prev.title && pending.current?.title === undefined) setTitle(item.title);
    if (item.content !== prev.content && pending.current?.content === undefined) setContent(item.content);
  }, [item.title, item.content, item.updated_at]);

  return { title, content, status, edit, flush, discard, settleTitle };
}
