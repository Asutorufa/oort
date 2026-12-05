import { useState } from "react";
import { errorText } from "../api";
import { desktop, type DesktopSettings, type DesktopStatus, type TrayMode } from "../api/desktop";
import { RefreshIcon, Spinner } from "../brand/Icons";
import { useToast } from "../components/common/Toast";
import { Switch } from "../components/ui";
import { useResource } from "../hooks/useResource";
import { useT, type Key } from "../i18n";

const MODES: { value: TrayMode; title: Key; desc: Key }[] = [
  { value: "auto", title: "desktop.mode.auto", desc: "desktop.mode.auto.desc" },
  { value: "on", title: "desktop.mode.on", desc: "desktop.mode.on.desc" },
  { value: "off", title: "desktop.mode.off", desc: "desktop.mode.off.desc" },
];

export function DesktopTrayView() {
  const t = useT();
  const toast = useToast();
  const res = useResource(desktop.status);
  const [saving, setSaving] = useState(false);
  const [probing, setProbing] = useState(false);

  // Latest status returned by save/probe; takes precedence over the initial fetch.
  const [latest, setLatest] = useState<DesktopStatus | null>(null);
  const data = latest ?? res.data;

  const save = async (patch: Partial<DesktopSettings>) => {
    if (!data) return;
    setSaving(true);
    try {
      const next = await desktop.save({ ...data.settings, ...patch });
      setLatest(next);
      if (next.warning) {
        toast(next.warning, "error");
      } else {
        toast(t("desktop.saved"));
      }
    } catch (err) {
      toast(errorText(err), "error");
    } finally {
      setSaving(false);
    }
  };

  const reprobe = async () => {
    setProbing(true);
    try {
      const next = await desktop.probe();
      setLatest(next);
    } catch (err) {
      toast(errorText(err), "error");
    } finally {
      setProbing(false);
    }
  };

  if (res.loading && !data) {
    return (
      <div className="dsk-loading">
        <Spinner size={16} />
      </div>
    );
  }

  if (res.error && !data) {
    return <p className="dsk-error">{res.error}</p>;
  }

  if (!data) return null;

  const { settings, runtime, probe, snapshot } = data;
  const stateLabel: Key =
    snapshot.state === "needs_approval"
      ? "desktop.status.needsApproval"
      : snapshot.state === "active"
        ? "desktop.status.running"
        : "desktop.status.idle";

  return (
    <div className="dsk-page">
      <section className="dsk-section">
        <div className="dsk-section-head">
          <div>
            <h2>{t("desktop.mode.title")}</h2>
            <p>{t("desktop.mode.hint")}</p>
          </div>
          <span className={`dsk-pill ${runtime.active ? "ok" : "muted"}`}>
            <i className={`dsk-dot ${runtime.active ? "ok" : "muted"}`} aria-hidden />
            {runtime.active ? t("desktop.status.active") : t("desktop.status.inactive")}
          </span>
        </div>

        <div className="dsk-modes" role="radiogroup" aria-label={t("desktop.mode.title")}>
          {MODES.map((m) => {
            const selected = settings.tray_mode === m.value;
            return (
              <button
                key={m.value}
                type="button"
                role="radio"
                aria-checked={selected}
                className={`dsk-mode ${selected ? "on" : ""}`}
                disabled={saving}
                onClick={() => void save({ tray_mode: m.value })}
              >
                <span className="dsk-mode-top">
                  <span className="dsk-mode-name">{t(m.title)}</span>
                  <span className={`dsk-radio ${selected ? "on" : ""}`} aria-hidden />
                </span>
                <span className="dsk-mode-desc">{t(m.desc)}</span>
              </button>
            );
          })}
        </div>

        {runtime.cli_override && (
          <p className="dsk-note">{t("desktop.override.cli", { mode: runtime.cli_override })}</p>
        )}
        {!runtime.cli_override && runtime.env_override && (
          <p className="dsk-note">{t("desktop.override.env", { mode: runtime.env_override })}</p>
        )}
        <p className="dsk-hint">{t("desktop.restartHint")}</p>
      </section>

      <section className="dsk-section">
        <div className="dsk-section-head">
          <div>
            <h2>{t("desktop.app.title")}</h2>
          </div>
        </div>
        <div className="dsk-rows">
          <div className="dsk-row">
            <div className="dsk-row-text">
              <div className="dsk-row-title">{t("desktop.background.title")}</div>
              <div className="dsk-row-desc">{t("desktop.background.desc")}</div>
            </div>
            <Switch
              checked={settings.background_mode}
              disabled={saving}
              ariaLabel={t("desktop.background.title")}
              onChange={(background_mode) => void save({ background_mode })}
            />
          </div>
          <div className="dsk-row">
            <div className="dsk-row-text">
              <div className="dsk-row-title">{t("desktop.login.title")}</div>
              <div className="dsk-row-desc">{t("desktop.login.desc")}</div>
            </div>
            <Switch
              checked={settings.launch_at_login}
              disabled={saving}
              ariaLabel={t("desktop.login.title")}
              onChange={(launch_at_login) => void save({ launch_at_login })}
            />
          </div>
          <div className="dsk-row">
            <div className="dsk-row-text">
              <div className="dsk-row-title">{t("desktop.browser.title")}</div>
              <div className="dsk-row-desc">{t("desktop.browser.desc", { url: runtime.server_url })}</div>
            </div>
            <Switch
              checked={settings.open_browser_on_launch}
              disabled={saving}
              ariaLabel={t("desktop.browser.title")}
              onChange={(open_browser_on_launch) => void save({ open_browser_on_launch })}
            />
          </div>
        </div>
      </section>

      <section className="dsk-section">
        <div className="dsk-section-head">
          <div>
            <h2>{t("desktop.probe.title")}</h2>
            <p className="mono">{probe.available ? t("desktop.probe.ok") : t("desktop.probe.headless")}</p>
          </div>
          <button type="button" className="btn small" disabled={probing} onClick={() => void reprobe()}>
            {probing ? <Spinner size={12} /> : <RefreshIcon size={12} />}
            {t("desktop.probe.reprobe")}
          </button>
        </div>

        {probe.reason && <p className="dsk-note">{probe.reason}</p>}

        <div className="dsk-grid">
          <div className="dsk-tile">
            <span className="dsk-label">{t("desktop.probe.platform")}</span>
            <span className="dsk-value mono">
              {probe.platform} · {probe.backend}
            </span>
            {!probe.tray_feature_compiled && (
              <span className="dsk-hint">{t("desktop.probe.featureMissing")}</span>
            )}
          </div>
          <div className="dsk-tile">
            <span className="dsk-label">{t("desktop.status.title")}</span>
            <span className="dsk-value">
              <span className={`dsk-state-badge is-${snapshot.state}`}>{t(stateLabel)}</span>
              <span className="dsk-tooltip mono">{snapshot.tooltip}</span>
            </span>
          </div>
          {probe.signals.map((sig) => (
            <div key={sig.name} className="dsk-tile">
              <span className="dsk-tile-top">
                <span className="dsk-label">{sig.name}</span>
                <span className={`dsk-sig is-${sig.status}`}>{sig.status}</span>
              </span>
              <span className="dsk-value mono">{sig.detail}</span>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
