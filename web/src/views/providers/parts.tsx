// Building blocks of the provider editor.
import { AnimatePresence, motion } from "motion/react";
import type { ReactNode } from "react";
import type { ProviderTest } from "../../api/types";
import { AlertIcon, CheckIcon, Spinner } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { fmtTokens } from "./form";

export function Section({ title, description, aside, children }: { title: string; description?: string; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="pf-section">
      <header className="pf-section-head">
        <div>
          <h3>{title}</h3>
          {description && <p>{description}</p>}
        </div>
        {aside}
      </header>
      <div className="pf-section-body">{children}</div>
    </section>
  );
}

export function Label({ children, hint, htmlFor }: { children: ReactNode; hint?: ReactNode; htmlFor?: string }) {
  return (
    <div className="pf-label">
      <label htmlFor={htmlFor}>{children}</label>
      {hint}
    </div>
  );
}

export function NumberField({
  value,
  onChange,
  placeholder,
  presets,
  suffix,
}: {
  value: number | null;
  onChange: (v: number | null) => void;
  placeholder: string;
  presets: number[];
  suffix?: string;
}) {
  return (
    <div className="pf-number">
      <div className="input-affix">
        <input
          inputMode="numeric"
          className="tabular"
          value={value ?? ""}
          placeholder={placeholder}
          onChange={(e) => {
            const raw = e.target.value.replace(/[^\d]/g, "");
            onChange(raw ? Number(raw) : null);
          }}
        />
        {suffix && <span className="affix-text">{suffix}</span>}
      </div>
      <div className="preset-chips">
        {presets.map((p) => (
          <button key={p} type="button" className={`mini-chip ${value === p ? "on" : ""}`} onClick={() => onChange(value === p ? null : p)}>
            {fmtTokens(p)}
          </button>
        ))}
      </div>
    </div>
  );
}

export function ResultBanner({ result }: { result: ProviderTest | "running" | null }) {
  const { t, fmt } = useI18n();
  return (
    <AnimatePresence mode="wait">
      {result && (
        <motion.div
          key={result === "running" ? "running" : `${result.ok}-${result.latency_ms}`}
          className={`pf-banner ${result === "running" ? "running" : result.ok ? "ok" : "fail"}`}
          initial={{ opacity: 0, y: 6, height: 0 }}
          animate={{ opacity: 1, y: 0, height: "auto" }}
          exit={{ opacity: 0, y: 4, height: 0 }}
          transition={{ duration: 0.18, ease: [0.2, 0, 0, 1] }}
        >
          <div className="pf-banner-inner">
            {result === "running" ? (
              <>
                <Spinner />
                <span>{t("prov.checking")}</span>
              </>
            ) : result.ok ? (
              <>
                <span className="pf-banner-icon">
                  <CheckIcon size={15} stroke={2} />
                </span>
                <span className="pf-banner-main">
                  <b>{t("prov.connected")}</b>
                  <span className="tabular">{fmt.ms(result.latency_ms)}</span>
                  {result.model_checked && (
                    <span>
                      · <span className="mono">{result.model_checked}</span>
                      {result.model_found === false ? t("prov.notListed") : result.model_found ? t("prov.available") : ""}
                    </span>
                  )}
                  {result.models.length > 0 && <span>· {t("prov.modelCount", { count: result.models.length })}</span>}
                </span>
              </>
            ) : (
              <>
                <span className="pf-banner-icon">
                  <AlertIcon size={15} />
                </span>
                <span className="pf-banner-main">
                  <b>{t("prov.failed")}</b>
                  {result.latency_ms > 0 && <span className="tabular">{fmt.ms(result.latency_ms)}</span>}
                  {result.error && <span className="pf-banner-error">{result.error}</span>}
                </span>
              </>
            )}
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

/** An optional number on a slider: unset shows "Default" and a dimmed track; Reset unsets it. */
export function SliderField({
  id,
  label,
  value,
  onChange,
  max,
  step,
  rest,
  hint,
}: {
  id: string;
  label: ReactNode;
  value: number | null | undefined;
  onChange: (v: number | null) => void;
  max: number;
  step: number;
  /** Where the knob sits while unset. */
  rest: number;
  hint?: ReactNode;
}) {
  const { t, fmt } = useI18n();
  return (
    <div className="pf-field">
      <Label
        htmlFor={id}
        hint={
          <span className="pf-temp-value">
            <span className="tabular">{value == null ? t("prov.default") : fmt.number(value, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}</span>
            {value != null && (
              <button type="button" className="text-btn" onClick={() => onChange(null)}>
                {t("common.reset")}
              </button>
            )}
          </span>
        }
      >
        {label}
      </Label>
      <input
        id={id}
        type="range"
        min={0}
        max={max}
        step={step}
        className={value == null ? "unset" : ""}
        style={{ ["--fill" as string]: `${((value ?? 0) / max) * 100}%` }}
        value={value ?? rest}
        onChange={(e) => onChange(Number(e.target.value))}
      />
      {hint && <span className="field-hint">{hint}</span>}
    </div>
  );
}
