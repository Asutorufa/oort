import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { auth, LoginError, type AuthStatus } from "../api/auth";
import { ChevronRightIcon, EyeIcon, EyeOffIcon, LockIcon, Spinner } from "../brand/Icons";
import { OortMark } from "../brand/OortMark";
import { LOCALES, useI18n } from "../i18n";
import { UNAUTHORIZED } from "./session";

type Gate =
  | { kind: "checking" }
  | { kind: "open" }
  | { kind: "login"; status: AuthStatus; expired: boolean }
  | { kind: "unreachable" };

/**
 * Shows the app only once the server says this browser may use the API (#108). With inbound
 * auth off, that is immediately. A 401 anywhere later swaps the app for the login screen; the
 * hash route is left alone, so signing in returns to the same place.
 */
export function AuthGate({ children }: { children: ReactNode }) {
  const [gate, setGate] = useState<Gate>({ kind: "checking" });

  const check = useCallback(async (expired = false) => {
    try {
      const st = await auth.status();
      setGate(st.authenticated ? { kind: "open" } : { kind: "login", status: st, expired });
    } catch {
      setGate({ kind: "unreachable" });
    }
  }, []);

  useEffect(() => {
    void check();
  }, [check]);

  useEffect(() => {
    const onExpired = () => {
      setGate((g) => (g.kind === "open" ? { kind: "checking" } : g));
      void check(true);
    };
    window.addEventListener(UNAUTHORIZED, onExpired);
    return () => window.removeEventListener(UNAUTHORIZED, onExpired);
  }, [check]);

  if (gate.kind === "open") return <>{children}</>;
  if (gate.kind === "checking") {
    return (
      <div className="auth-splash" aria-busy="true">
        <OortMark size={28} animated />
      </div>
    );
  }
  if (gate.kind === "unreachable") return <Unreachable onRetry={() => void check()} />;
  return <LoginView status={gate.status} expired={gate.expired} onSignedIn={() => setGate({ kind: "open" })} />;
}

function Unreachable({ onRetry }: { onRetry: () => void }) {
  const { t } = useI18n();
  return (
    <div className="auth-shell">
      <main className="auth-main">
        <section className="auth-card auth-card-compact">
          <p className="auth-sub">{t("auth.login.unreachable")}</p>
          <button type="button" className="btn primary auth-submit" onClick={onRetry}>
            {t("auth.login.retry")}
          </button>
        </section>
      </main>
    </div>
  );
}

function LoginView({ status, expired, onSignedIn }: { status: AuthStatus; expired: boolean; onSignedIn: () => void }) {
  const { t, locale, setLocale } = useI18n();
  const hasPassword = status.methods.includes("password");
  const [method, setMethod] = useState<"password" | "token">(hasPassword ? "password" : "token");
  const [secret, setSecret] = useState("");
  const [visible, setVisible] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lockedUntil, setLockedUntil] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => input.current?.focus(), [method]);

  // Counts the lockout down.
  useEffect(() => {
    if (!lockedUntil) return;
    const timer = window.setInterval(() => {
      const n = Date.now();
      setNow(n);
      if (n >= lockedUntil) setLockedUntil(null);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [lockedUntil]);

  const remaining = lockedUntil ? Math.max(1, Math.ceil((lockedUntil - now) / 1000)) : 0;
  const target = window.location.hash && window.location.hash !== "#/" ? window.location.hash : null;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!secret || busy || lockedUntil) return;
    setBusy(true);
    setError(null);
    try {
      await auth.login(method === "password" ? { password: secret } : { token: secret.trim() });
      setSecret("");
      onSignedIn();
    } catch (err) {
      if (err instanceof LoginError && err.status === 429) {
        const wait = err.retryAfter ?? 60;
        setNow(Date.now());
        setLockedUntil(Date.now() + wait * 1000);
      } else if (err instanceof LoginError && err.status === 401) {
        setError(t("auth.login.invalid"));
      } else {
        setError(err instanceof Error ? err.message : String(err));
      }
      setSecret("");
      input.current?.focus();
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="auth-shell">
      <header className="auth-top">
        <div className="auth-brand">
          <OortMark size={20} />
          <span>Oort</span>
        </div>
        <span className="auth-host" title={window.location.origin}>
          <i className="auth-dot" aria-hidden />
          <span>{window.location.host}</span>
        </span>
      </header>

      <main className="auth-main">
        <section className="auth-card" aria-labelledby="auth-title">
          <div className="auth-head">
            <div className="auth-title-row">
              <h1 id="auth-title">{t("auth.login.title")}</h1>
              <span className="auth-mode">{t(`auth.mode.${status.mode}`)}</span>
            </div>
            <p className="auth-sub">{t("auth.login.subtitle")}</p>
          </div>

          {expired && !error && !lockedUntil && <div className="auth-note">{t("auth.login.expired")}</div>}

          <form className="auth-form" onSubmit={(e) => void submit(e)}>
            <div className="auth-field">
              <div className="auth-label-row">
                <label htmlFor="auth-secret">{t(method === "password" ? "auth.login.password" : "auth.login.token")}</label>
                <span className="auth-tag">{t(method === "password" ? "auth.login.passwordTag" : "auth.login.tokenTag")}</span>
              </div>
              <div className="auth-input-wrap">
                <input
                  ref={input}
                  id="auth-secret"
                  className="mono"
                  type={visible ? "text" : "password"}
                  value={secret}
                  autoComplete={method === "password" ? "current-password" : "off"}
                  autoCapitalize="off"
                  spellCheck={false}
                  // Lets password managers remember the instance password.
                  name={method === "password" ? "password" : "token"}
                  aria-invalid={!!error}
                  onChange={(e) => {
                    setSecret(e.target.value);
                    setError(null);
                  }}
                />
                <button
                  type="button"
                  className="auth-eye"
                  aria-label={t(visible ? "auth.login.hide" : "auth.login.show")}
                  title={t(visible ? "auth.login.hide" : "auth.login.show")}
                  onClick={() => setVisible((v) => !v)}
                >
                  {visible ? <EyeOffIcon size={15} /> : <EyeIcon size={15} />}
                </button>
              </div>
              {error && (
                <div className="auth-error" role="alert">
                  {error}
                </div>
              )}
            </div>

            {lockedUntil && (
              <div className="auth-banner" role="alert">
                <LockIcon size={15} />
                <div>
                  <div className="auth-banner-title">{t("auth.login.rateLimited")}</div>
                  <div className="auth-banner-body">{t("auth.login.retryIn", { seconds: remaining })}</div>
                </div>
              </div>
            )}

            <button type="submit" className="btn primary auth-submit" disabled={!secret || busy || !!lockedUntil}>
              {busy ? <Spinner size={14} /> : null}
              <span>{t("auth.login.submit")}</span>
              {!busy && <ChevronRightIcon size={14} />}
            </button>

            {hasPassword && status.methods.includes("token") && (
              <button
                type="button"
                className="text-btn auth-switch"
                onClick={() => {
                  setMethod((m) => (m === "password" ? "token" : "password"));
                  setSecret("");
                  setError(null);
                }}
              >
                {t(method === "password" ? "auth.login.useToken" : "auth.login.usePassword")}
              </button>
            )}
          </form>

          <div className="auth-meta">
            {target && <span className="auth-target mono">{t("auth.login.target", { route: target })}</span>}
            <span>{t("auth.login.cookieNote")}</span>
          </div>
        </section>
      </main>

      <footer className="auth-foot">
        <span className="mono">GET /api/auth/status → authenticated: false</span>
        <span className="auth-langs" role="group" aria-label="Language">
          {LOCALES.map((l, i) => (
            <span key={l.id}>
              {i > 0 && <span aria-hidden> · </span>}
              <button type="button" className={`auth-lang ${l.id === locale ? "on" : ""}`} aria-pressed={l.id === locale} title={l.native} onClick={() => setLocale(l.id)}>
                {l.code}
              </button>
            </span>
          ))}
        </span>
      </footer>
    </div>
  );
}
