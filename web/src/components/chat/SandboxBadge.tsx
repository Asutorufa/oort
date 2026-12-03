import type { SandboxRun } from "../../api/sandbox";
import { AlertIcon, LockIcon } from "../../brand/Icons";
import { useT, type Key } from "../../i18n";

type Network = SandboxRun["network"];

const BADGE: Record<Network, Key> = {
  offline: "sandbox.badge.offline",
  network: "sandbox.badge.network",
  domains: "sandbox.badge.domains",
  unsandboxed: "sandbox.badge.unsandboxed",
};

/** `Sandboxed · Offline` / `Sandboxed · Network` / `Unsandboxed` (#103). */
export function SandboxBadge({ network, driver }: { network: Network; driver?: string }) {
  const t = useT();
  const tone = network === "unsandboxed" ? "warn" : network === "offline" ? "" : "net";
  return (
    <span className={`sbx-badge ${tone}`} title={driver && driver !== "none" ? driver : undefined}>
      {network === "unsandboxed" ? <AlertIcon size={11} /> : <LockIcon size={11} />}
      {t(BADGE[network])}
    </span>
  );
}

/** Shown under a failed sandboxed command the sandbox probably stopped, with one-click retries. */
export function SandboxBlockedCard({ run, command, cwd, onPrompt }: { run: SandboxRun; command: string; cwd?: string; onPrompt?: (text: string) => Promise<void> | void }) {
  const t = useT();
  if (!run.blocked) return null;
  const network = run.blocked === "network";
  return (
    <section className="sbx-blocked">
      <header className="sbx-blocked-head">
        <span className="sbx-blocked-icon">
          <LockIcon size={15} />
        </span>
        <h4>{t(network ? "sandbox.blocked.network" : "sandbox.blocked.filesystem")}</h4>
        <span className="pill warn mono">{network ? "network · offline" : "EPERM / EROFS"}</span>
      </header>
      <div className="sbx-blocked-cmd">
        <code className="mono">{command}</code>
        {cwd && <span className="mono">{cwd}</span>}
        <span>{t(network ? "sandbox.blocked.networkBody" : "sandbox.blocked.filesystemBody")}</span>
      </div>
      {onPrompt && (
        <div className="sbx-blocked-actions">
          <button type="button" className="btn small" onClick={() => void onPrompt(t("sandbox.retryUnsandboxedPrompt", { command }))}>
            {t("sandbox.retryUnsandboxed")}
          </button>
          {network && (
            <button type="button" className="btn small primary" onClick={() => void onPrompt(t("sandbox.allowNetworkPrompt", { command }))}>
              {t("sandbox.allowNetwork")}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
