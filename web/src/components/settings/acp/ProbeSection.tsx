import { capabilityBadges, type AcpProbe } from "../../../api/acp";
import { useI18n } from "../../../i18n";

export type Probe = { state: "running" } | { state: "done"; report: AcpProbe } | { state: "failed"; error: string };

/** What the last test found: read-only. The button that runs it is in the head of the page. */
export function ProbeSection({ probe }: { probe: Probe | undefined }) {
  const { t, fmt } = useI18n();
  const report = probe?.state === "done" ? probe.report : null;
  const failed = probe?.state === "failed" ? probe.error : report && !report.ok ? report.error : null;
  // The modes have a row of their own, so their count is not among the capabilities.
  const capabilities = report?.ok ? [...capabilityBadges({ ...report, modes: [] }), ...(report.capabilities.resume ? ["session/resume"] : [])] : [];
  const about = report?.ok
    ? [
        report.agent_info && `${report.agent_info.title ?? report.agent_info.name} ${report.agent_info.version}`,
        t("acp.caps.protocol", { version: report.protocol_version, ms: report.latency_ms }),
        t("acp.caps.testedAt", { when: fmt.relative(Date.parse(report.tested_at)) }),
      ].filter(Boolean)
    : [];
  return (
    <section className={`acp-section ${failed ? "is-warn" : ""}`}>
      <div className="acp-section-head">
        <div className="acp-section-title">
          <h2>{t("acp.caps.title")}</h2>
          {!probe && <p>{t("acp.caps.notRun")}</p>}
          {probe?.state === "running" && <p>{t("acp.testing")}</p>}
          {about.length > 0 && <p>{about.join(" · ")}</p>}
        </div>
      </div>
      {report?.ok && (
        <dl className="acp-found">
          <Found label={t("acp.caps.capabilities")} items={capabilities.map((c) => ({ id: c, name: c }))} on />
          <Found label={t("acp.caps.modes")} items={report.modes} />
        </dl>
      )}
      {failed && (
        <>
          <div className="ssh-diag-text">
            <h2>{t("acp.caps.failed")}</h2>
            <p className="ssh-diag-msg mono">{failed}</p>
          </div>
          {report?.stderr && report.stderr.length > 0 && (
            <details className="acp-stderr">
              <summary>{t("acp.caps.stderr")}</summary>
              <pre className="mono">{report.stderr.join("\n")}</pre>
            </details>
          )}
        </>
      )}
    </section>
  );
}

function Found({ label, items, on }: { label: string; items: { id: string; name: string }[]; on?: boolean }) {
  if (items.length === 0) return null;
  return (
    <div className="acp-found-row">
      <dt>{label}</dt>
      <dd className="acp-badges">
        {items.map((i) => (
          <span key={i.id} className={`acp-cap ${on ? "on" : ""}`}>
            {i.name}
          </span>
        ))}
      </dd>
    </div>
  );
}
