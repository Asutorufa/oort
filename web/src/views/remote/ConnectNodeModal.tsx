import { useEffect, useRef, useState } from "react";
import { errorText } from "../../api";
import { nodes, type NodeEnrollment, type RemoteNode } from "../../api/nodes";
import { AlertIcon, CheckIcon, Spinner } from "../../brand/Icons";
import { ErrorBar, Modal } from "../../components/common";
import { SegmentedControl, Switch } from "../../components/ui";
import { useI18n } from "../../i18n";
import { addressIssue, connectCommand, guessOs, installCommand, NODE_OSES, type NodeOs } from "../../lib/nodeInstall";
import { CopyCommand } from "./CopyCommand";

const OS_LABEL: Record<NodeOs, string> = { linux: "Linux", macos: "macOS", windows: "Windows" };
const POLL_MS = 2_000;

/**
 * Creates a one-time token and shows what to run on the other machine, then waits for it to
 * connect. With `node`, pairs that one again.
 */
export function ConnectNodeModal({ node, onConnected, onClose }: { node?: RemoteNode; onConnected: (n: RemoteNode) => void; onClose: () => void }) {
  const { t, fmt } = useI18n();
  const [os, setOs] = useState<NodeOs>(() => (NODE_OSES as string[]).includes(node?.os ?? "") ? (node!.os as NodeOs) : guessOs(navigator.platform));
  const [service, setService] = useState(false);
  const [enrollment, setEnrollment] = useState<NodeEnrollment | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [connected, setConnected] = useState<RemoteNode | null>(null);
  const asked = useRef(false);
  const nodeId = node?.id;

  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    nodes.enroll({ node_id: nodeId }).then(setEnrollment, (e) => setError(errorText(e)));
  }, [nodeId]);

  // The machine that was not there when this opened (or the one being paired again) is the one.
  const known = useRef<Set<string> | null>(null);
  useEffect(() => {
    if (connected) return;
    const look = () =>
      nodes.list().then(
        (list) => {
          known.current ??= new Set(list.map((n) => n.id));
          const found = list.find((n) => n.online && (nodeId ? n.id === nodeId : !known.current?.has(n.id)));
          if (found) setConnected(found);
        },
        () => {},
      );
    void look();
    const timer = window.setInterval(look, POLL_MS);
    return () => window.clearInterval(timer);
  }, [nodeId, connected]);

  const issue = enrollment && addressIssue(enrollment.server_url);

  return (
    <Modal title={node ? t("node.connect.again", { name: node.name }) : t("node.connect.title")} subtitle={t("node.connect.desc")} onClose={onClose}>
      <div className="node-connect">
        <ErrorBar error={error} />
        {!enrollment && !error && <div className="ssh-muted">{t("common.loading")}</div>}
        {enrollment && (
          <>
            <SegmentedControl<NodeOs>
              size="sm"
              ariaLabel={t("node.connect.os")}
              value={os}
              onChange={setOs}
              options={NODE_OSES.map((o) => ({ value: o, label: OS_LABEL[o] }))}
            />
            {issue && (
              <p className="node-note warn">
                <AlertIcon size={14} />
                <span>{t(issue === "loopback" ? "node.connect.loopback" : "node.connect.insecure")}</span>
              </p>
            )}
            <div className="node-step">
              <span className="field-label">{t("node.connect.install")}</span>
              <CopyCommand command={installCommand(os)} />
            </div>
            <div className="node-step">
              <span className="field-label">{t("node.connect.run")}</span>
              <CopyCommand command={connectCommand(os, enrollment.command, service)} />
              <span className="ssh-muted">{t("node.connect.expires", { when: fmt.relative(Date.parse(enrollment.expires_at)) })}</span>
            </div>
            <Switch
              size="sm"
              checked={service}
              onChange={setService}
              label={t("node.connect.service")}
              description={t(os === "linux" ? "node.connect.serviceBoot" : "node.connect.serviceSignIn")}
            />
            <div className="node-step">
              <p className="node-note">
                <AlertIcon size={14} />
                <span>{t("node.connect.exposure")}</span>
              </p>
              <dl className="node-options">
                <dt className="mono">{os === "windows" ? "--root C:\\src\\app --root D:\\data" : "--root ~/src/app --root /srv/data"}</dt>
                <dd>{t("node.connect.rootExample")}</dd>
                <dt className="mono">--read-only</dt>
                <dd>{t("node.connect.readOnlyExample")}</dd>
                <dt className="mono">--no-exec</dt>
                <dd>{t("node.connect.noExecExample")}</dd>
              </dl>
            </div>
          </>
        )}
        <div className="row actions node-connect-foot">
          <span className="node-wait" role="status">
            {connected ? <CheckIcon size={14} /> : enrollment && <Spinner size={13} />}
            {connected ? t("node.connect.done", { name: connected.name }) : enrollment && t("node.connect.waiting")}
          </span>
          <span className="spacer" />
          {connected ? (
            <button type="button" className="primary" onClick={() => onConnected(connected)}>
              {t("node.connect.open")}
            </button>
          ) : (
            <button type="button" className="ghost" onClick={onClose}>
              {t("common.close")}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}
