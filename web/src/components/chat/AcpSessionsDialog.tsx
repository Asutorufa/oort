/** Discover & import an ACP agent's own sessions (`session/list`, #126). */
import { useEffect, useState } from "react";
import { errorText } from "../../api";
import { acp, type AcpListedSessions } from "../../api/acp";
import { BranchIcon, Spinner } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useI18n } from "../../i18n";
import { ErrorBar, Modal } from "../common";
import { useToast } from "../common/Toast";
import { Checkbox } from "../ui";

export function AcpSessionsDialog({ agentId, agentName, cwd, onClose, onImported }: { agentId: string; agentName: string; cwd?: string | null; onClose: () => void; onImported?: () => void }) {
  const { t, fmt } = useI18n();
  const toast = useToast();
  const [onlyCwd, setOnlyCwd] = useState(!!cwd);
  const [data, setData] = useState<AcpListedSessions | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setData(null);
    setError(null);
    acp
      .listSessions(agentId, onlyCwd && cwd ? cwd : undefined)
      .then((d) => live && setData(d))
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [agentId, cwd, onlyCwd]);

  const adopt = async (sessionId: string, sessionCwd: string, title: string | undefined, fork: boolean) => {
    setBusy(`${sessionId}:${fork}`);
    setError(null);
    try {
      const d = await acp.importSession(agentId, { acp_session_id: sessionId, cwd: sessionCwd, title, fork });
      toast(t(fork ? "acp3.forked" : "acp3.sessions.imported"));
      onImported?.();
      onClose();
      navigate("chat", d.id);
    } catch (e) {
      setError(errorText(e));
      setBusy(null);
    }
  };

  return (
    <Modal title={t("acp3.sessions.title", { name: agentName })} subtitle={t("acp3.sessions.sub")} onClose={onClose}>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      {cwd && <Checkbox checked={onlyCwd} onChange={setOnlyCwd} label={`${t("acp3.sessions.cwdFilter")} · ${cwd}`} />}
      {!data && !error && (
        <div className="ssh-probe-wait">
          <Spinner size={12} />
        </div>
      )}
      {data && data.sessions.length === 0 && <div className="ssh-muted">{t("acp3.sessions.empty")}</div>}
      {data && data.sessions.length > 0 && (
        <ul className="acp3-sessions">
          {data.sessions.map((s) => (
            <li key={s.session_id} className="acp3-session">
              <div className="acp3-session-text">
                <b>{s.title || t("acp3.sessions.untitled")}</b>
                <span className="mono ssh-muted">
                  cwd: {s.cwd} · {s.session_id}
                  {s.updated_at && !Number.isNaN(Date.parse(s.updated_at)) ? ` · ${fmt.relative(Date.parse(s.updated_at))}` : ""}
                </span>
              </div>
              {s.oort_session_id ? (
                <button type="button" className="btn small" onClick={() => navigate("chat", s.oort_session_id!)}>
                  {t("acp3.sessions.open1")}
                </button>
              ) : (
                <div className="row">
                  {data.can_fork && (
                    <button type="button" className="btn small" disabled={!!busy} onClick={() => void adopt(s.session_id, s.cwd, s.title, true)}>
                      {busy === `${s.session_id}:true` ? <Spinner size={12} /> : <BranchIcon size={12} />}
                      {t("acp3.sessions.forkAttach")}
                    </button>
                  )}
                  <button type="button" className="btn small primary" disabled={!!busy} onClick={() => void adopt(s.session_id, s.cwd, s.title, false)}>
                    {busy === `${s.session_id}:false` && <Spinner size={12} />}
                    {t("acp3.sessions.attach")}
                  </button>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
    </Modal>
  );
}
