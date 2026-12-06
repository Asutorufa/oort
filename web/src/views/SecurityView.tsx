import { useState, type FormEvent, type ReactNode } from "react";
import { errorText } from "../api";
import { auth, type ApiToken, type AuthConfig, type CreatedApiToken, type LoginSession } from "../api/auth";
import { AlertIcon, CheckIcon, CopyIcon, KeyIcon, MonitorIcon, PlusIcon, Spinner } from "../brand/Icons";
import { copyText } from "../components/common";
import { useToast } from "../components/common/Toast";
import { useResource } from "../hooks/useResource";
import { useI18n, type Key } from "../i18n";
import { UNAUTHORIZED } from "../auth/session";

const EXPIRY_CHOICES: (number | null)[] = [30, 90, 365, null];

const PhoneIcon = ({ size = 16 }: { size?: number }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="icon-svg">
    <rect x="6.5" y="2.5" width="11" height="19" rx="2.5" />
    <path d="M11 18.5h2" />
  </svg>
);

/** "macOS · Chrome 131" from a user agent; `null` when it says nothing recognizable. */
export function describeAgent(ua: string | null): { label: string | null; mobile: boolean } {
  if (!ua) return { label: null, mobile: false };
  const mobile = /Mobi|Android|iPhone|iPad/i.test(ua);
  const os = /iPhone/.test(ua)
    ? "iPhone"
    : /iPad/.test(ua)
      ? "iPad"
      : /Android/.test(ua)
        ? "Android"
        : /Mac OS X|Macintosh/.test(ua)
          ? "macOS"
          : /Windows/.test(ua)
            ? "Windows"
            : /CrOS/.test(ua)
              ? "ChromeOS"
              : /Linux/.test(ua)
                ? "Linux"
                : null;
  const browser = (() => {
    const pick = (re: RegExp, name: string) => {
      const m = ua.match(re);
      return m ? `${name} ${m[1].split(".")[0]}` : null;
    };
    return (
      pick(/Edg\/([\d.]+)/, "Edge") ??
      pick(/OPR\/([\d.]+)/, "Opera") ??
      pick(/Firefox\/([\d.]+)/, "Firefox") ??
      pick(/(?:Chrome|CriOS)\/([\d.]+)/, "Chrome") ??
      (/Safari\//.test(ua) ? pick(/Version\/([\d.]+)/, "Safari") ?? "Safari" : null) ??
      pick(/^curl\/([\d.]+)/, "curl")
    );
  })();
  const label = [os, browser].filter(Boolean).join(" · ");
  return { label: label || ua.slice(0, 60), mobile };
}

export function SecurityView() {
  const { t } = useI18n();
  const cfg = useResource(auth.config);
  const sessions = useResource(auth.sessions, 30_000);
  const tokens = useResource(auth.tokens);

  if (cfg.loading && !cfg.data) {
    return (
      <div className="sec-loading">
        <Spinner size={16} />
      </div>
    );
  }
  if (!cfg.data) return <p className="sec-error">{cfg.error}</p>;
  const c = cfg.data;

  return (
    <div className="sec-page">
      {!c.auth_required && (
        <div className="sec-warn" role="note">
          <AlertIcon size={16} />
          <div>
            <div className="sec-warn-title">{t("security.off.title")}</div>
            <div className="sec-warn-body">{t("security.off.body")}</div>
          </div>
        </div>
      )}
      <Summary c={c} />
      {c.via === "proxy" && c.proxy_user && <p className="sec-hint">{t("security.via.proxy", { user: c.proxy_user })}</p>}
      {c.via === "token" && <p className="sec-hint">{t("security.via.token")}</p>}
      <Sessions cfg={c} list={sessions.data} error={sessions.error} reload={sessions.reload} />
      <Tokens cfg={c} list={tokens.data} error={tokens.error} reload={tokens.reload} />
    </div>
  );
}

function Summary({ c }: { c: AuthConfig }) {
  const { t } = useI18n();
  return (
    <section className="sec-summary">
      <div className="sec-tile">
        <span className="sec-label">{t("security.summary.mode")}</span>
        <span className="sec-value">
          <i className={`sec-dot ${c.auth_required ? "ok" : "warn"}`} aria-hidden />
          {t(`security.mode.${c.mode}` as Key)}
        </span>
        <span className="sec-mono">--auth-mode {c.mode}</span>
      </div>
      <div className="sec-tile">
        <span className="sec-label">{t("security.summary.listen")}</span>
        <span className="sec-mono strong">{c.listen ?? window.location.host}</span>
        <span className="sec-sub">{t("security.summary.csrf")}</span>
      </div>
      <div className="sec-tile">
        <span className="sec-label">{t("security.summary.proxies")}</span>
        <span className="sec-mono strong">{c.trusted_proxies.join(", ")}</span>
        <span className="sec-sub">{c.proxy_header ? t("security.summary.header", { header: c.proxy_header }) : t("security.summary.noHeader")}</span>
      </div>
    </section>
  );
}

function SectionHead({ title, desc, children }: { title: string; desc: string; children?: ReactNode }) {
  return (
    <div className="sec-head">
      <div>
        <h2>{title}</h2>
        <p>{desc}</p>
      </div>
      {children}
    </div>
  );
}

function Sessions({ cfg, list, error, reload }: { cfg: AuthConfig; list: LoginSession[] | null; error: string | null; reload: () => Promise<void> }) {
  const { t, fmt } = useI18n();
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const current = list?.find((s) => s.current);

  const run = async (key: string, f: () => Promise<unknown>, after?: () => void) => {
    setBusy(key);
    try {
      await f();
      after?.();
      await reload();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
    }
  };
  // Ending our own session: the gate takes over.
  const signedOut = () => window.dispatchEvent(new Event(UNAUTHORIZED));

  return (
    <section className="sec-section">
      <SectionHead title={t("security.sessions.title")} desc={t("security.sessions.desc", { days: cfg.session_ttl_days })}>
        <div className="sec-head-actions">
          {current && (
            <button type="button" className="btn small" disabled={!!busy} onClick={() => void run("self", auth.logout, signedOut)}>
              {t("security.signOut")}
            </button>
          )}
          {cfg.auth_required && !!list?.length && (
            <button
              type="button"
              className="btn small danger-outline"
              disabled={!!busy}
              onClick={() => {
                if (window.confirm(t("security.sessions.confirmAll"))) void run("all", auth.logoutAll, current ? signedOut : undefined);
              }}
            >
              {busy === "all" && <Spinner size={12} />}
              {t("security.sessions.signOutAll")}
            </button>
          )}
        </div>
      </SectionHead>
      {error && !list && <p className="sec-error">{error}</p>}
      {list && list.length === 0 && <div className="sec-empty">{t("security.sessions.empty")}</div>}
      {list && list.length > 0 && (
        <ul className="sec-list">
          {list.map((s) => {
            const { label, mobile } = describeAgent(s.user_agent);
            return (
              <li key={s.id} className="sec-row">
                <span className={`sec-icon ${s.current ? "current" : ""}`}>{mobile ? <PhoneIcon /> : <MonitorIcon size={16} />}</span>
                <div className="sec-row-text">
                  <div className="sec-row-title">
                    <span>{label ?? t("security.sessions.unknownDevice")}</span>
                    {s.current && <span className="sec-badge">{t("security.sessions.current")}</span>}
                  </div>
                  <div className="sec-row-sub mono" title={s.user_agent ?? undefined}>
                    {[s.ip, t("security.sessions.lastSeen", { when: fmt.relative(s.last_seen_at) })].filter(Boolean).join(" · ")}
                  </div>
                </div>
                {s.current ? (
                  <span className="sec-id mono">{s.id.slice(-8)}</span>
                ) : (
                  <button type="button" className="btn small sec-revoke" disabled={!!busy} onClick={() => void run(s.id, () => auth.revokeSession(s.id))}>
                    {busy === s.id && <Spinner size={12} />}
                    {t("security.sessions.revoke")}
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

function Tokens({ cfg, list, error, reload }: { cfg: AuthConfig; list: ApiToken[] | null; error: string | null; reload: () => Promise<void> }) {
  const { t, fmt } = useI18n();
  const toast = useToast();
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [days, setDays] = useState<number | null>(90);
  const [busy, setBusy] = useState<string | null>(null);
  const [created, setCreated] = useState<CreatedApiToken | null>(null);
  const [copied, setCopied] = useState(false);

  const create = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setBusy("create");
    try {
      const tok = await auth.createToken(name.trim(), days);
      setCreated(tok);
      setCopied(false);
      setCreating(false);
      setName("");
      await reload();
    } catch (err) {
      toast(errorText(err), "error");
    } finally {
      setBusy(null);
    }
  };

  const revoke = async (tok: ApiToken) => {
    if (!window.confirm(t("security.tokens.confirmRevoke", { name: tok.name }))) return;
    setBusy(tok.id);
    try {
      await auth.revokeToken(tok.id);
      if (created?.id === tok.id) setCreated(null);
      await reload();
    } catch (err) {
      toast(errorText(err), "error");
    } finally {
      setBusy(null);
    }
  };

  const now = Date.now();
  return (
    <section className="sec-section">
      <SectionHead title={t("security.tokens.title")} desc={t("security.tokens.desc")}>
        {!creating && (
          <button type="button" className="btn small primary" onClick={() => setCreating(true)}>
            <PlusIcon size={13} />
            {t("security.tokens.create")}
          </button>
        )}
      </SectionHead>

      {creating && (
        <form className="sec-create" onSubmit={(e) => void create(e)}>
          <label className="field sec-create-name">
            <span className="field-label">{t("security.tokens.name")}</span>
            <input autoFocus value={name} maxLength={100} placeholder={t("security.tokens.namePlaceholder")} onChange={(e) => setName(e.target.value)} />
          </label>
          <label className="field">
            <span className="field-label">{t("security.tokens.expiry")}</span>
            <select value={days ?? ""} onChange={(e) => setDays(e.target.value ? Number(e.target.value) : null)}>
              {EXPIRY_CHOICES.map((d) => (
                <option key={d ?? "never"} value={d ?? ""}>
                  {d ? t("security.tokens.expiry.days", { count: d }) : t("security.tokens.expiry.never")}
                </option>
              ))}
            </select>
          </label>
          <div className="sec-create-actions">
            <button type="button" className="btn small" onClick={() => setCreating(false)}>
              {t("security.cancel")}
            </button>
            <button type="submit" className="btn small primary" disabled={!name.trim() || busy === "create"}>
              {busy === "create" && <Spinner size={12} />}
              {t("security.tokens.create")}
            </button>
          </div>
        </form>
      )}

      {created && (
        <div className="sec-reveal" role="status">
          <div className="sec-reveal-text">
            <span className="sec-reveal-title">{t("security.tokens.reveal")}</span>
            <code className="sec-reveal-token">{created.token}</code>
          </div>
          <div className="sec-reveal-actions">
            <button
              type="button"
              className="btn small"
              onClick={() => {
                void copyText(created.token).then(() => setCopied(true));
              }}
            >
              {copied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
              {t(copied ? "security.tokens.copied" : "security.tokens.copy")}
            </button>
            <button type="button" className="btn small ghost" onClick={() => setCreated(null)}>
              {t("security.tokens.done")}
            </button>
          </div>
        </div>
      )}

      {error && !list && <p className="sec-error">{error}</p>}
      {list && list.length === 0 && !created && <div className="sec-empty">{t("security.tokens.empty")}</div>}
      {list && list.length > 0 && (
        <ul className="sec-list">
          {list.map((tok) => {
            const expired = tok.expires_at !== null && tok.expires_at <= now;
            const parts = [
              `${tok.prefix}…`,
              tok.last_used_at ? t("security.tokens.lastUsed", { when: fmt.relative(tok.last_used_at) }) : t("security.tokens.neverUsed"),
              expired ? t("security.tokens.expired") : tok.expires_at ? t("security.tokens.expiresAt", { when: fmt.relative(tok.expires_at) }) : t("security.tokens.noExpiry"),
            ];
            return (
              <li key={tok.id} className={`sec-row ${expired ? "expired" : ""}`}>
                <span className="sec-icon">
                  <KeyIcon size={16} />
                </span>
                <div className="sec-row-text">
                  <div className="sec-row-title">
                    <span>{tok.name}</span>
                  </div>
                  <div className="sec-row-sub mono" title={fmt.date(tok.created_at)}>
                    {parts.join(" · ")}
                  </div>
                </div>
                <button type="button" className="btn small sec-revoke danger-text" disabled={busy === tok.id} onClick={() => void revoke(tok)}>
                  {busy === tok.id && <Spinner size={12} />}
                  {t("security.tokens.revoke")}
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {cfg.cli_tokens > 0 && <p className="sec-hint">{t("security.tokens.cli", { count: cfg.cli_tokens })}</p>}
    </section>
  );
}
