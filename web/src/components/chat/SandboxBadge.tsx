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
