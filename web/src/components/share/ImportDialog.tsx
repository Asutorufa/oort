import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, providers } from "../../api";
import { share, type AgentPayload, type PromptPayload, type ShareBundle, type ShareGrants, type ShareImport, type ShareImportReport, type ShareWanted } from "../../api/share";
import { APPROVAL_POLICIES, type ApprovalPolicy, type ConflictStrategy, type Provider } from "../../api/types";
import { Spinner, UploadIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { Modal } from "../common";
import { useToast } from "../common/Toast";
import { Checkbox, SegmentedControl, Select } from "../ui";
import { kindKey } from "./BundleShare";
import { announceImport } from "./events";
import { ShareCard } from "./ShareCard";
import { useShareActions } from "./useShareActions";

const VIEW = { bot: "bots", preset: "presets", prompt_template: "skills" } as const;
type Granted = "builtin_groups" | "mcp_servers" | "skills";
const PARTS: { id: Granted; label: Key }[] = [
  { id: "builtin_groups", label: "share.import.groups" },
  { id: "mcp_servers", label: "share.import.mcp" },
  { id: "skills", label: "share.import.skills" },
];

/** Import a share file: read it, see what it asks for, choose what it gets. */
export function ImportDialog({ file, onClose }: { file?: Blob; onClose: () => void }) {
  const t = useT();
  const [read, setRead] = useState<{ bundle: ShareBundle; ignored: string[] } | null>(null);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  const open = useCallback(async (source: Blob | string) => {
    setError(null);
    try {
      setRead(await share.decode(source));
    } catch (e) {
      setRead(null);
      setError(errorText(e));
    }
  }, []);
  useEffect(() => {
    if (file) void open(file);
  }, [file, open]);

  return (
    <Modal title={t("share.import.title")} subtitle={t("share.import.subtitle")} size="lg" onClose={onClose}>
      {error && (
        <p className="backup-error" role="alert">
          {error}
        </p>
      )}
      {read ? (
        <Review key={read.bundle.meta.exported_at + read.bundle.meta.name} {...read} onBack={() => setRead(null)} onDone={onClose} />
      ) : (
        <div
          className={`share-drop ${over ? "over" : ""}`}
          onDragOver={(e) => {
            e.preventDefault();
            setOver(true);
          }}
          onDragLeave={() => setOver(false)}
          onDrop={(e) => {
            e.preventDefault();
            e.stopPropagation();
            setOver(false);
            const dropped = e.dataTransfer.files[0];
            if (dropped) void open(dropped);
          }}
        >
          <UploadIcon size={20} />
          <textarea className="mono" rows={5} value={text} placeholder={t("share.import.drop")} aria-label={t("share.import.drop")} onChange={(e) => setText(e.target.value)} />
          <input ref={input} type="file" accept=".json,.png,application/json,image/png" hidden onChange={(e) => e.target.files?.[0] && void open(e.target.files[0])} />
          <div className="share-actions">
            <button type="button" className="btn" onClick={() => input.current?.click()}>
              {t("share.import.choose")}
            </button>
            <button type="button" className="btn primary" disabled={!text.trim()} onClick={() => void open(text)}>
              {t("share.import.read")}
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

const NONE: ShareGrants = { builtin_groups: [], mcp_servers: [], skills: [], approval_policy: undefined };

function Review({ bundle, ignored, onBack, onDone }: { bundle: ShareBundle; ignored: string[]; onBack: () => void; onDone: () => void }) {
  const t = useT();
  const toast = useToast();
  const agent = bundle.kind === "prompt_template" ? null : (bundle.payload as AgentPayload);
  const [strategy, setStrategy] = useState<ConflictStrategy>("rename");
  const [name, setName] = useState(bundle.meta.name);
  const [provider, setProvider] = useState<string | null>(null);
  const [model, setModel] = useState<string | null>(null);
  const [grants, setGrants] = useState<ShareGrants | null>(null);
  const [report, setReport] = useState<ShareImportReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [list, setList] = useState<Provider[]>([]);
  const { busy, run } = useShareActions();
  useEffect(() => {
    providers.list().then(setList, () => undefined);
  }, []);

  const request = (g: ShareGrants): ShareImport => ({ bundle, strategy, name: name.trim() || undefined, provider_id: provider ?? undefined, model: model ?? undefined, grants: g });
  // Every change is tried first: the server says what would happen.
  useEffect(() => {
    let gone = false;
    const timer = window.setTimeout(() => {
      share.import(request(grants ?? NONE), true).then(
        (r) => {
          if (gone) return;
          setReport(r);
          setError(null);
          // What stays inside of the chat is on to begin with; the rest is for the person to allow.
          setGrants((g) => g ?? { ...NONE, builtin_groups: r.builtin_groups.filter((w) => w.available && !w.sensitive).map((w) => w.name) });
        },
        (e) => !gone && setError(errorText(e)),
      );
    }, 200);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [bundle, strategy, name, provider, model, grants]); // eslint-disable-line react-hooks/exhaustive-deps

  const allow = (part: Granted, item: string, on: boolean) => setGrants((g) => ({ ...(g ?? NONE), [part]: on ? [...(g ?? NONE)[part], item] : (g ?? NONE)[part].filter((x) => x !== item) }));
  const providerId = provider ?? report?.provider?.provider_id ?? null;
  const chosen = list.find((p) => p.id === providerId);
  const known = APPROVAL_POLICIES.find((p) => p.value === report?.requested_approval);
  const asked = known ? t(known.label) : report?.requested_approval;
  const blocked = !report || report.action === "skip" || error !== null || (agent !== null && !providerId);

  const apply = () =>
    run("import", async () => {
      const done = await share.import(request(grants ?? NONE), false);
      await announceImport();
      toast(t("share.import.done", { name: done.name }));
      onDone();
      // The roster shows a new bot next to the others; its editor would hide that it is there.
      navigate(VIEW[bundle.kind], bundle.kind === "bot" ? null : done.id);
    });

  return (
    <>
      <div className="share-grid even">
        <div className="share-card-frame">
          <ShareCard bundle={bundle} />
        </div>
        <div className="share-side">
          <label className="share-field">
            <span className="export-label">{t("share.import.name")}</span>
            <input value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          {report?.conflict && (
            <div className="share-field">
              <span className="backup-warn">{t("share.import.conflict", { name: name.trim() })}</span>
              <SegmentedControl<ConflictStrategy>
                full
                size="sm"
                ariaLabel={t("backup.strategy")}
                value={strategy}
                onChange={setStrategy}
                options={[
                  { value: "rename", label: t("backup.strategy.rename") },
                  { value: "overwrite", label: t("backup.strategy.overwrite") },
                  { value: "skip", label: t("backup.strategy.skip") },
                ]}
              />
            </div>
          )}
          {agent && (
            <>
              <div className="share-field">
                <span className="export-label">{t("share.import.provider")}</span>
                <Select
                  ariaLabel={t("share.import.provider")}
                  placeholder={t("share.import.pickProvider")}
                  value={providerId}
                  onChange={(v) => {
                    setProvider(v);
                    // The file's model may be unknown to another provider.
                    setModel("");
                  }}
                  options={list.map((p) => ({ value: p.id, label: p.name }))}
                />
              </div>
              <label className="share-field">
                <span className="export-label">{t("share.import.model")}</span>
                <input className="mono" value={model ?? report?.provider?.model ?? ""} placeholder={chosen?.default_model || t("share.import.modelDefault")} onChange={(e) => setModel(e.target.value)} />
                {agent.model.model && <span className="share-note">{t("share.import.madeFor", { model: [agent.model.vendor, agent.model.model].filter(Boolean).join(" / ") })}</span>}
              </label>
            </>
          )}
        </div>
      </div>

      {report && agent && (
        <div className="share-field">
          <span className="backup-preview-title">{t("share.import.asks")}</span>
          <p className="share-note">{t("share.import.asksHint")}</p>
          {PARTS.map(({ id, label }) =>
            report[id].length === 0 ? null : (
              <div key={id} className="share-wants" role="group" aria-label={t(label)}>
                <span className="export-label">{t(label)}</span>
                {report[id].map((w) => (
                  <Want key={w.name} want={w} label={id === "builtin_groups" && w.available ? t(`groups.${w.name}` as Key) : w.name} on={grants?.[id].includes(w.name) ?? false} onChange={(on) => allow(id, w.name, on)} />
                ))}
              </div>
            ),
          )}
          <div className="share-wants">
            <span className="export-label">{t("share.import.approval")}</span>
            <SegmentedControl<ApprovalPolicy>
              size="sm"
              ariaLabel={t("share.import.approval")}
              value={grants?.approval_policy ?? report.approval_policy ?? "auto_readonly"}
              onChange={(v) => setGrants((g) => ({ ...(g ?? NONE), approval_policy: v }))}
              options={APPROVAL_POLICIES.map((p) => ({ value: p.value, label: t(p.label) }))}
            />
            {asked && report.requested_approval !== report.approval_policy && (
              <span className="share-note">{t("share.import.approvalAsked", { policy: asked })}</span>
            )}
          </div>
        </div>
      )}

      <div className="share-field">
        <span className="export-label">{t("share.import.prompt")}</span>
        <pre className="share-prompt">{agent ? agent.system_prompt : (bundle.payload as PromptPayload).prompt}</pre>
      </div>
      {ignored.length > 0 && (
        <p className="backup-warn">{t("share.import.ignored", { fields: ignored.join(", ") })}</p>
      )}
      {error && (
        <p className="backup-error" role="alert">
          {error}
        </p>
      )}
      <div className="modal-foot">
        <span className="share-note">{t(kindKey(bundle.kind))}</span>
        <span className="spacer" />
        <button type="button" className="btn" onClick={onBack}>
          {t("share.import.back")}
        </button>
        <button type="button" className="btn primary" disabled={blocked || busy !== null} onClick={() => void apply()}>
          {busy && <Spinner size={12} />}
          {t(`share.import.apply.${report?.action ?? "create"}` as Key, { name: report?.name ?? name })}
        </button>
      </div>
    </>
  );
}

function Want({ want, label, on, onChange }: { want: ShareWanted; label: string; on: boolean; onChange: (on: boolean) => void }) {
  const t = useT();
  return (
    <div className="share-want">
      <Checkbox checked={on && want.available} disabled={!want.available} onChange={onChange} label={label} />
      {!want.available ? <span className="pill warn">{t("share.import.missing")}</span> : want.sensitive ? <span className="pill">{t("share.import.sensitive")}</span> : null}
    </div>
  );
}
