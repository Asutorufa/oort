import { useEffect, useState } from "react";
import { errorText } from "../api";
import { sandbox, type SandboxDefaultNetwork, type SandboxDriverKind, type SandboxDriverStatus, type SandboxSettings, type SandboxStatus } from "../api/sandbox";
import { AlertIcon, CopyIcon, RefreshIcon, Spinner, XIcon } from "../brand/Icons";
import { HeaderActions } from "../components/settings/MasterDetail";
import { useToast } from "../components/common/Toast";
import { SegmentedControl, Switch } from "../components/ui";
import { useResource } from "../hooks/useResource";
import { useT, type Key } from "../i18n";

const DRIVERS: SandboxDriverKind[] = ["auto", "seatbelt", "bwrap", "srt", "docker", "none"];

const LABEL: Record<SandboxDriverKind, Key> = {
  auto: "sandbox.driver.auto",
  seatbelt: "sandbox.driver.seatbelt",
  bwrap: "sandbox.driver.bwrap",
  srt: "sandbox.driver.srt",
  docker: "sandbox.driver.docker",
  none: "sandbox.driver.none",
};

/** Detail line under a driver card: its resolved path, or what it enforces. */
function cardDetail(t: ReturnType<typeof useT>, d: SandboxDriverStatus): string {
  if (d.kind === "none") return t("sandbox.driverDesc.none");
  if (d.availability.status === "available" && d.availability.path) return d.availability.path;
  const key = `sandbox.driverDesc.${d.driver}` as Key;
  return d.driver === "none" ? t("sandbox.driverDesc.none") : t(key);
}

function DriverCard({ status, selected, onSelect, disabled }: { status: SandboxDriverStatus; selected: boolean; onSelect: () => void; disabled: boolean }) {
  const t = useT();
  const ok = status.availability.status === "available";
  const label = status.kind === "auto" ? `${t(LABEL.auto)} (${status.driver === "none" ? "—" : status.driver})` : t(LABEL[status.kind]);
  const reason = status.availability.status === "unavailable" ? status.availability.reason : undefined;
  return (
    <button type="button" className={`sbx-driver ${selected ? "on" : ""}`} aria-pressed={selected} disabled={disabled} onClick={onSelect} title={reason}>
      <span className="sbx-driver-top">
        <span className="sbx-driver-name">{label}</span>
        {status.kind === "none" ? (
          <span className="sbx-state warn">{t("sandbox.unsandboxed")}</span>
        ) : ok ? (
          <span className="sbx-state ok">
            <i className="sbx-dot" aria-hidden />
            {t("sandbox.available")}
          </span>
        ) : (
          <span className="sbx-state warn">{t("sandbox.unavailable")}</span>
        )}
      </span>
      <span className="sbx-driver-detail mono">{cardDetail(t, status)}</span>
    </button>
  );
}

/** Editable list of strings (paths or domains). */
function ListEditor({ items, placeholder, onChange, disabled, tone }: { items: string[]; placeholder: string; onChange: (next: string[]) => void; disabled: boolean; tone?: "danger" | "warn" }) {
  const t = useT();
  const [draft, setDraft] = useState("");
  const add = () => {
    const v = draft.trim();
    if (!v) return;
    if (!items.includes(v)) onChange([...items, v]);
    setDraft("");
  };
  return (
    <div className="sbx-list">
      {items.length > 0 && (
        <div className="sbx-chips">
          {items.map((it) => (
            <span key={it} className={`sbx-chip mono ${tone ?? ""}`}>
              <span className="sbx-chip-text">{it}</span>
              <button type="button" className="sbx-chip-x" aria-label={t("sandbox.remove", { item: it })} disabled={disabled} onClick={() => onChange(items.filter((x) => x !== it))}>
                <XIcon size={12} />
              </button>
            </span>
          ))}
        </div>
      )}
      <div className="sbx-add">
        <input
          className="mono"
          value={draft}
          placeholder={placeholder}
          disabled={disabled}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && add()}
        />
        <button type="button" className="btn small" disabled={disabled || !draft.trim()} onClick={add}>
          {t("sandbox.add")}
        </button>
      </div>
    </div>
  );
}

/** A text field saved when it loses focus. */
function LazyInput({ value, placeholder, onCommit, disabled }: { value: string; placeholder: string; onCommit: (v: string) => void; disabled: boolean }) {
  const [v, setV] = useState(value);
  useEffect(() => setV(value), [value]);
  return (
    <input
      className="mono"
      value={v}
      placeholder={placeholder}
      disabled={disabled}
      onChange={(e) => setV(e.target.value)}
      onBlur={() => v.trim() !== value && onCommit(v.trim())}
      onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && (e.target as HTMLInputElement).blur()}
    />
  );
}

function CopyLine({ text }: { text: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <div className="sbx-copy">
      <code className="mono">{text}</code>
      <button
        type="button"
        className="btn small"
        onClick={() => {
          void navigator.clipboard?.writeText(text).then(() => {
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1500);
          });
        }}
      >
        <CopyIcon size={13} />
        {t(copied ? "sandbox.copied" : "sandbox.copy")}
      </button>
    </div>
  );
}

/** Settings → Sandbox (#103): driver selection with live probes, network / approval policy, filesystem confinement. */
export function SandboxView() {
  const t = useT();
  const toast = useToast();
  const res = useResource(sandbox.get);
  const [status, setStatus] = useState<SandboxStatus | null>(null);
  const [busy, setBusy] = useState<"save" | "probe" | null>(null);
  useEffect(() => {
    if (res.data) setStatus(res.data);
  }, [res.data]);

  if (!status) {
    return res.error ? (
      <div className="error-text">{res.error}</div>
    ) : (
      <div className="sbx-loading" role="status" aria-label={t("common.loading")}>
        <Spinner size={18} />
      </div>
    );
  }
  const s = status.settings;
  const active = status.active;
  const selectedStatus = status.drivers.find((d) => d.kind === s.driver);
  const off = s.driver === "none";
  const unavailable = !off && !active.enforcing;
  const usesSrt = active.driver === "srt";
  const usesDocker = active.driver === "docker";

  const save = async (patch: Partial<SandboxSettings>) => {
    setBusy("save");
    try {
      setStatus(await sandbox.save({ ...s, ...patch }));
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
    }
  };
  const probe = async () => {
    setBusy("probe");
    try {
      setStatus(await sandbox.probe());
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
    }
  };

  const pill = off ? (
    <span className="pill warn mono">{t("sandbox.statusOff")}</span>
  ) : active.enforcing ? (
    <span className="pill ok mono">{t("sandbox.statusActive", { driver: active.driver })}</span>
  ) : (
    <span className="pill warn mono">{t("sandbox.statusUnavailable", { driver: active.driver })}</span>
  );

  const networkOptions: { value: SandboxDefaultNetwork; label: string }[] = [
    { value: "disabled", label: t("sandbox.network.disabled") },
    ...(usesSrt || s.network === "allow_domains" ? [{ value: "allow_domains" as const, label: t("sandbox.network.allowDomains") }] : []),
    { value: "full", label: t("sandbox.network.full") },
  ];
  const disabled = busy === "save";
  const unavailableReason = active.availability.status === "unavailable" ? active.availability : null;

  return (
    <div className="sbx-page">
      <HeaderActions>
        {busy && <Spinner size={14} />}
        {pill}
      </HeaderActions>

      {unavailable && unavailableReason && (
        <section className="sbx-section sbx-banner" role="status">
          <div className="sbx-banner-head">
            <span className="sbx-banner-icon">
              <AlertIcon size={16} />
            </span>
            <div className="sbx-banner-text">
              <h2>{t("sandbox.unavailableTitle")}</h2>
              <p>{t("sandbox.unavailableBody", { reason: unavailableReason.reason })}</p>
            </div>
            <button type="button" className="btn small" disabled={!!busy} onClick={() => void probe()}>
              <RefreshIcon size={13} />
              {t("sandbox.reprobe")}
            </button>
          </div>
          {unavailableReason.hint && <CopyLine text={unavailableReason.hint} />}
        </section>
      )}

      <section className="sbx-section">
        <header className="sbx-section-head">
          <div>
            <h2>{t("sandbox.driverHeading")}</h2>
            <p>{t("sandbox.driverHint")}</p>
          </div>
          {!unavailable && (
            <button type="button" className="btn small" disabled={!!busy} onClick={() => void probe()}>
              <RefreshIcon size={13} />
              {t("sandbox.reprobe")}
            </button>
          )}
        </header>
        <div className="sbx-drivers">
          {DRIVERS.map((k) => {
            const d = status.drivers.find((x) => x.kind === k);
            return d ? <DriverCard key={k} status={d} selected={s.driver === k} disabled={disabled} onSelect={() => s.driver !== k && void save({ driver: k })} /> : null;
          })}
        </div>
        {selectedStatus?.availability.status === "unavailable" && !unavailable && <p className="sbx-note">{selectedStatus.availability.reason}</p>}
      </section>

      {!off && (
        <section className="sbx-section">
          <header className="sbx-section-head">
            <div>
              <h2>{t("sandbox.networkHeading")}</h2>
            </div>
          </header>
          <div className="sbx-grid">
            <div className="sbx-tile">
              <span className="sbx-label">{t("sandbox.defaultNetwork")}</span>
              <SegmentedControl<SandboxDefaultNetwork> size="sm" full value={s.network} options={networkOptions} disabled={disabled} onChange={(network) => void save({ network })} ariaLabel={t("sandbox.defaultNetwork")} />
              <span className="sbx-hint">{t("sandbox.networkHint")}</span>
            </div>
            <div className="sbx-tile">
              <Switch
                checked={s.auto_approve_offline && active.enforcing}
                disabled={disabled || !active.enforcing}
                onChange={(v) => void save({ auto_approve_offline: v })}
                label={t("sandbox.autoApprove")}
                description={active.enforcing ? t("sandbox.autoApproveHint") : t("sandbox.autoApproveDisabled")}
              />
            </div>
            <div className="sbx-tile">
              <Switch checked={s.allow_local_binding} disabled={disabled} onChange={(v) => void save({ allow_local_binding: v })} label={t("sandbox.localBinding")} description={t("sandbox.localBindingHint")} />
            </div>
            {s.driver === "srt" && (
              <div className="sbx-tile">
                <span className="sbx-label">{t("sandbox.srtPath")}</span>
                <LazyInput value={s.srt_path ?? ""} placeholder={t("sandbox.autoDetect")} disabled={disabled} onCommit={(v) => void save({ srt_path: v || null })} />
              </div>
            )}
          </div>

          {(usesSrt || s.network === "allow_domains") && (
            <div className="sbx-sub">
              <span className="sbx-label">{t("sandbox.domainsHeading")}</span>
              <span className="sbx-hint">{t("sandbox.domainsHint")}</span>
              <ListEditor items={s.allowed_domains} placeholder={t("sandbox.domainPlaceholder")} disabled={disabled} onChange={(allowed_domains) => void save({ allowed_domains })} />
            </div>
          )}
        </section>
      )}

      {(usesDocker || s.driver === "docker") && (
        <section className="sbx-section">
          <header className="sbx-section-head">
            <div>
              <h2>{t("sandbox.containerHeading")}</h2>
              <p>{t("sandbox.containerHint")}</p>
            </div>
            <span className="pill mono">run --rm</span>
          </header>
          <div className="sbx-grid">
            <div className="sbx-tile">
              <span className="sbx-label">{t("sandbox.dockerImage")}</span>
              <LazyInput value={s.docker_image} placeholder="docker.io/library/debian:stable-slim" disabled={disabled} onCommit={(docker_image) => void save({ docker_image })} />
            </div>
            <div className="sbx-tile">
              <span className="sbx-label">{t("sandbox.dockerBinary")}</span>
              <LazyInput value={s.docker_binary ?? ""} placeholder={t("sandbox.autoDetect")} disabled={disabled} onCommit={(v) => void save({ docker_binary: v || null })} />
            </div>
          </div>
        </section>
      )}

      {!off && (
        <section className="sbx-section">
          <header className="sbx-section-head">
            <div>
              <h2>{t("sandbox.fsHeading")}</h2>
              <p>{t("sandbox.fsHint")}</p>
            </div>
          </header>
          <div className="sbx-grid">
            <div className="sbx-tile">
              <span className="sbx-label">{t("sandbox.writable")}</span>
              <span className="mono sbx-value">{t("sandbox.writableBuiltin", { temp: status.temp_dir })}</span>
              <span className="sbx-label sub">{t("sandbox.extraWritable")}</span>
              <ListEditor items={s.extra_writable} placeholder={t("sandbox.pathPlaceholder")} disabled={disabled} onChange={(extra_writable) => void save({ extra_writable })} />
            </div>
            <div className="sbx-tile">
              <span className="sbx-label">{t("sandbox.denyRead")}</span>
              <span className="mono sbx-value danger">{status.default_deny_read.join(", ")}</span>
              <span className="sbx-label sub">{t("sandbox.extraDenyRead")}</span>
              <ListEditor items={s.extra_deny_read} tone="danger" placeholder={t("sandbox.pathPlaceholder")} disabled={disabled} onChange={(extra_deny_read) => void save({ extra_deny_read })} />
            </div>
            <div className="sbx-tile">
              <span className="sbx-label">{t("sandbox.denyWrite")}</span>
              <span className="mono sbx-value warn">{status.default_deny_write.join(", ")}</span>
              <span className="sbx-label sub">{t("sandbox.extraDenyWrite")}</span>
              <ListEditor items={s.extra_deny_write} tone="warn" placeholder={t("sandbox.relPathPlaceholder")} disabled={disabled} onChange={(extra_deny_write) => void save({ extra_deny_write })} />
            </div>
          </div>
        </section>
      )}
    </div>
  );
}
