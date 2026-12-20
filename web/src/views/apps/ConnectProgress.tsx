// The first start of a local connector (#262): checks its runtime, lets `npx` / `uvx` download
// the package (only the first time, so it may take a minute), starts it once, then saves it.
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useRef, useState } from "react";
import { appsPreflight, errorText, mcpServers, type RuntimeCheck } from "../../api";
import type { McpServer, McpServerInput } from "../../api/types";
import { AlertIcon, CheckIcon } from "../../brand/Icons";
import { Modal } from "../../components/common";
import { useT, type Key } from "../../i18n";
import { connectorRuntime, type ConnectInput, type Connector } from "../../lib/connectors";
import { fade } from "../../lib/motion";
import { ConnectorIcon } from "./ConnectorIcon";

/** The first start may download a package: wait up to two minutes. */
const FIRST_START_SECS = 120;

const STAGES = ["checking", "downloading", "starting", "done"] as const;
type Stage = (typeof STAGES)[number];

export type Progress =
  | { connector: Connector; stage: Stage; tools?: number }
  | { connector: Connector; stage: "missing"; runtime: string; missing: { what: "runtime" | "chrome"; check: RuntimeCheck }[] }
  | { connector: Connector; stage: "failed"; error: string; retry: () => void };

/** Runs a local card's connection; `save` creates or updates its MCP server. Closing the
 * dialog lets it finish out of sight (`onDone` / `onError` report the result). */
export function useLocalConnect(save: (c: Connector, body: McpServerInput) => Promise<McpServer>, onDone: (c: Connector) => void, onError: (c: Connector, error: string) => void) {
  const [progress, show] = useState<Progress | null>(null);
  const hidden = useRef(false);
  const setProgress = (p: Progress) => {
    if (!hidden.current) show(p);
    else if (p.stage === "failed") onError(p.connector, p.error);
  };

  const run = async (c: Connector, input: ConnectInput, body: McpServerInput) => {
    hidden.current = false;
    const rt = connectorRuntime(c, input);
    if (!rt) return;
    try {
      setProgress({ connector: c, stage: "checking" });
      const pf = await appsPreflight(rt.command, rt.chrome);
      if (!pf.ok) {
        const missing = [
          ...(pf.runtime.found ? [] : [{ what: "runtime" as const, check: pf.runtime }]),
          ...(pf.chrome && !pf.chrome.found ? [{ what: "chrome" as const, check: pf.chrome }] : []),
        ];
        return setProgress({ connector: c, stage: "missing", runtime: rt.command, missing });
      }
      setProgress({ connector: c, stage: "downloading" });
      const test = await mcpServers.test(null, body, FIRST_START_SECS);
      if (!test.ok) throw new Error(test.error ?? "");
      setProgress({ connector: c, stage: "starting" });
      await save(c, body);
      setProgress({ connector: c, stage: "done", tools: test.tools.length });
      onDone(c);
    } catch (e) {
      setProgress({ connector: c, stage: "failed", error: errorText(e), retry: () => void run(c, input, body) });
    }
  };
  return {
    progress,
    start: run,
    close: () => {
      hidden.current = true;
      show(null);
    },
  };
}

export function ConnectProgressModal({ progress: p, onClose }: { progress: Progress; onClose: () => void }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  const c = p.connector;
  const name = t(`apps.${c.id}.name` as Key);
  const at = STAGES.indexOf(p.stage as Stage);
  const working = at >= 0 && at < STAGES.length - 1;
  const [logOpen, setLogOpen] = useState(false);
  return (
    <Modal
      title={
        <span className="app-modal-title">
          <span className="app-icon">
            <ConnectorIcon id={c.id} />
          </span>
          {t("apps.progress.title", { name })}
        </span>
      }
      onClose={onClose}
    >
      <div className="app-progress" aria-live="polite">
        {working && (
          <div className="app-progress-bar" role="progressbar" aria-label={t(`apps.progress.${p.stage}` as Key)}>
            {reduced ? <span className="app-progress-fill still" /> : <motion.span className="app-progress-fill" initial={{ x: "-100%" }} animate={{ x: "250%" }} transition={{ duration: 1.4, ease: "easeInOut", repeat: Infinity }} />}
          </div>
        )}
        {at >= 0 && (
          <ol className="app-stages">
            {STAGES.map((s, i) => (
              <li key={s} className={i < at || p.stage === "done" ? "done" : i === at ? "now" : ""}>
                <span className="app-stage-dot">{(i < at || p.stage === "done") && <CheckIcon size={11} />}</span>
                {t(`apps.progress.${s}` as Key, { tools: p.stage === "done" ? (p.tools ?? 0) : 0 })}
              </li>
            ))}
          </ol>
        )}
        <AnimatePresence initial={false}>
          {p.stage === "missing" && (
            <motion.div key="missing" className="app-progress-problem" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fade}>
              {p.missing.map((m) => (
                <p key={m.what}>
                  <AlertIcon size={14} />
                  <span>
                    {m.what === "chrome" ? t("apps.missing.chrome") : t(p.runtime === "uvx" ? "apps.missing.uvx" : "apps.missing.npx")}{" "}
                    <a href={m.check.install_url} target="_blank" rel="noreferrer">
                      {t("apps.missing.install")}
                    </a>
                  </span>
                </p>
              ))}
              {p.missing.some((m) => m.what === "chrome") && <small>{t("apps.missing.chromeAlt")}</small>}
            </motion.div>
          )}
          {p.stage === "failed" && (
            <motion.div key="failed" className="app-progress-problem" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fade}>
              <p>
                <AlertIcon size={14} />
                <span>{t("apps.progress.failed")}</span>
              </p>
              <button type="button" className="btn ghost small" aria-expanded={logOpen} onClick={() => setLogOpen((v) => !v)}>
                {t(logOpen ? "apps.progress.hideLog" : "apps.progress.showLog")}
              </button>
              {logOpen && <pre className="app-progress-log">{p.error}</pre>}
            </motion.div>
          )}
        </AnimatePresence>
        {p.stage === "downloading" && <small className="app-muted">{t("apps.progress.firstTime")}</small>}
      </div>
      <div className="modal-actions">
        <span className="spacer" />
        {p.stage === "failed" && (
          <button type="button" className="btn ghost" onClick={p.retry}>
            {t("apps.progress.retry")}
          </button>
        )}
        <button type="button" className={`btn ${p.stage === "done" ? "primary" : "ghost"}`} onClick={onClose}>
          {t(p.stage === "done" ? "apps.done" : working ? "apps.progress.background" : "common.close")}
        </button>
      </div>
    </Modal>
  );
}
