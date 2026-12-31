import { useState } from "react";
import { errorText } from "../../../api";
import { acp } from "../../../api/acp";
import { useT } from "../../../i18n";
import { ErrorBar, Modal } from "../../common";
import { useToast } from "../../common/Toast";

/** Agents pasted as a JSON object. */
export function ImportModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const t = useT();
  const toast = useToast();
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async () => {
    setError(null);
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (e) {
      setError((e as Error).message);
      return;
    }
    setBusy(true);
    try {
      const r = await acp.import(parsed as Record<string, unknown>);
      toast(t("acp.imported", { created: r.created.length, updated: r.updated.length }));
      onDone();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal title={t("acp.import.title")} subtitle={t("acp.import.desc")} onClose={onClose}>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <textarea
        className="mono acp-import"
        rows={14}
        spellCheck={false}
        value={text}
        placeholder={'{\n  "codex": {\n    "name": "Codex",\n    "transport": { "type": "stdio", "command": "codex-acp", "env": { "OPENAI_API_KEY": "${OPENAI_API_KEY}" } }\n  }\n}'}
        onChange={(e) => setText(e.target.value)}
      />
      <div className="row actions">
        <span className="spacer" />
        <button type="button" className="ghost" onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button type="button" className="primary" disabled={busy || !text.trim()} onClick={() => void run()}>
          {t("acp.import.run")}
        </button>
      </div>
    </Modal>
  );
}
