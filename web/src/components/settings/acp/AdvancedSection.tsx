import { motion } from "motion/react";
import { useState } from "react";
import { ChevronDown } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import type { AcpForm } from "../../../lib/acpForm";
import { spring } from "../../../lib/motion";
import { Field, Toggle } from "../../forms";
import { Collapse } from "../../ui";
import type { SetField, SetOption } from "./ConnectionSection";
import { SecretRows } from "./SecretRows";

/** What is rarely changed: environment or headers, the process, and what Oort does for the agent. */
export function AdvancedSection({ agentId, form, set, setOpt }: { agentId?: string; form: AcpForm; set: SetField; setOpt: SetOption }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const o = form.options;
  const remote = form.kind === "remote";
  const count = Object.keys(remote ? form.headers : form.env).length;
  const seconds = (raw: string) => Number(raw.replace(/\D/g, ""));
  return (
    <section className="acp-section">
      <button type="button" className="pf-disclosure" aria-expanded={open} onClick={() => setOpen(!open)}>
        <div>
          <h2>{t("acp.advanced.title")}</h2>
          <p>
            {t(remote ? "acp.advanced.subHeaders" : "acp.advanced.subEnv")}
            {/* What is set in here must not go unseen while it is closed. */}
            {count > 0 && ` · ${t(remote ? "acp.advanced.headersSet" : "acp.advanced.envSet", { n: count })}`}
          </p>
        </div>
        <motion.span animate={{ rotate: open ? 180 : 0 }} transition={spring} className="pf-disclosure-chev">
          <ChevronDown size={16} />
        </motion.span>
      </button>
      <Collapse open={open}>
        <div className="acp-advanced">
          {remote ? (
            <SecretRows key={agentId} title={t("acp.headers.title")} hint={t("acp.env.hint")} value={form.headers} onChange={(v) => set("headers", v)} addLabel={t("acp.kv.addHeader")} allSecret />
          ) : (
            <SecretRows key={agentId} title={t("acp.env.title")} hint={t("acp.env.hint")} value={form.env} onChange={(v) => set("env", v)} addLabel={t("acp.kv.add")} />
          )}
          {form.kind === "stdio" && <Toggle checked={form.inherit_env} onChange={(v) => set("inherit_env", v)} label={t("acp.field.inheritEnv")} />}
          <div className="acp-group">
            <h3>{t("acp.lifecycle.title")}</h3>
            <div className="grid2">
              <Field label={t("acp.field.idleTtl")} hint={t("acp.field.idleTtlHint")}>
                <input className="mono" inputMode="numeric" value={String(o.idle_ttl_secs)} onChange={(e) => setOpt("idle_ttl_secs", seconds(e.target.value) || 0)} />
              </Field>
              <Field label={t("acp.field.startup")}>
                <input className="mono" inputMode="numeric" value={String(o.startup_timeout_secs)} onChange={(e) => setOpt("startup_timeout_secs", seconds(e.target.value) || 30)} />
              </Field>
            </div>
            <Toggle checked={o.auto_restart} onChange={(v) => setOpt("auto_restart", v)} label={t("acp.field.autoRestart")} description={t("acp.field.autoRestartHint")} />
          </div>
          <div className="acp-group">
            <div>
              <h3>{t("acp3.caps.title")}</h3>
              <p>{t("acp3.caps.sub")}</p>
            </div>
            <Toggle checked={o.delegate_terminal} onChange={(v) => setOpt("delegate_terminal", v)} label={t("acp3.caps.terminal")} description={t("acp3.caps.terminalHint")} />
            <Toggle checked={o.delegate_fs} onChange={(v) => setOpt("delegate_fs", v)} label={t("acp3.caps.fs")} description={t("acp3.caps.fsHint")} />
          </div>
        </div>
      </Collapse>
    </section>
  );
}
