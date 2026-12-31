import { useEffect, useState } from "react";
import { PlusIcon, TrashIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";

const isReference = (v: string) => /^env:[A-Za-z_]\w*$/.test(v.trim()) || v.includes("${");
const SENSITIVE = /key|token|secret|password|auth|credential|cookie|session/i;

/** Key/value rows with an "+ Add" button in the head and masked / plain / reference tags. */
export function SecretRows({
  title,
  hint,
  value,
  onChange,
  addLabel,
  allSecret,
}: {
  title: string;
  hint: string;
  value: Record<string, string>;
  onChange: (v: Record<string, string>) => void;
  addLabel: string;
  allSecret?: boolean;
}) {
  const t = useT();
  const [rows, setRows] = useState(() => Object.entries(value));
  useEffect(() => setRows(Object.entries(value)), [value]); // eslint-disable-line react-hooks/exhaustive-deps
  const commit = (next: [string, string][]) => {
    setRows(next);
    onChange(Object.fromEntries(next.filter(([k]) => k.trim()).map(([k, v]) => [k.trim(), v])));
  };
  return (
    <div className="acp-group">
      <div className="acp-section-head">
        <div className="acp-section-title">
          <h3>{title}</h3>
          <p>{hint}</p>
        </div>
        <button type="button" className="btn small" onClick={() => setRows([...rows, ["", ""]])}>
          <PlusIcon size={13} />
          {addLabel}
        </button>
      </div>
      {rows.length > 0 && (
        <div className="acp-kv">
          {rows.map(([k, v], i) => {
            const secret = allSecret || SENSITIVE.test(k);
            const tag = isReference(v) ? "reference" : secret ? "masked" : "plain";
            return (
              <div className="acp-kv-row" key={i}>
                <input className="mono" value={k} placeholder={t("acp.kv.key")} spellCheck={false} autoCapitalize="off" onChange={(e) => commit(rows.map((r, j) => (j === i ? [e.target.value, r[1]] : r)))} />
                <input
                  className="mono"
                  type={secret && !isReference(v) ? "password" : "text"}
                  autoComplete="off"
                  value={v}
                  placeholder="${VAR}"
                  spellCheck={false}
                  onChange={(e) => commit(rows.map((r, j) => (j === i ? [r[0], e.target.value] : r)))}
                />
                <span className={`acp-tag ${tag}`}>{t(`acp.kv.${tag}`)}</span>
                <button type="button" className="btn ghost icon" aria-label={t("common.delete")} title={t("common.delete")} onClick={() => commit(rows.filter((_, j) => j !== i))}>
                  <TrashIcon size={14} />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
