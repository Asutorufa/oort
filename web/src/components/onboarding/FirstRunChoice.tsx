import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { providers } from "../../api";
import { CheckIcon, SparkIcon, TerminalIcon } from "../../brand/Icons";
import { OortMark } from "../../brand/OortMark";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { backdrop, dialog } from "../../lib/motion";
import { setUiMode, useUiMode, type UiMode } from "../../lib/uiMode";
import { needsOnboarding } from "../../lib/uiModeModel";

const CHOICES: { mode: UiMode; icon: typeof SparkIcon; title: Key; body: Key; tag: Key; points: Key[] }[] = [
  {
    mode: "everyday",
    icon: SparkIcon,
    title: "onboard.everyday.title",
    body: "onboard.everyday.body",
    tag: "onboard.everyday.tag",
    points: ["onboard.everyday.p1", "onboard.everyday.p2"],
  },
  {
    mode: "workbench",
    icon: TerminalIcon,
    title: "onboard.workbench.title",
    body: "onboard.workbench.body",
    tag: "onboard.workbench.tag",
    points: ["onboard.workbench.p1", "onboard.workbench.p2"],
  },
];

/**
 * First launch (#255): with no view mode chosen and no model provider configured, ask how Oort
 * will be used (step 1), then send the person to add a model (step 2).
 */
export function FirstRunChoice() {
  const t = useT();
  const ui = useUiMode();
  const [providerCount, setProviderCount] = useState<number | null>(null);
  const [step, setStep] = useState<1 | 2>(1);
  const [pick, setPick] = useState<UiMode>("everyday");
  const [closed, setClosed] = useState(false);

  useEffect(() => {
    providers
      .list()
      .then((l) => setProviderCount(l.length))
      .catch(() => setProviderCount(null));
  }, []);

  const open = !closed && (step === 2 || needsOnboarding(ui, ui.loaded, providerCount));
  const choose = () => {
    setUiMode(pick);
    setStep(2);
  };

  return (
    <AnimatePresence>
      {open && (
        <motion.div key="first-run" className="modal-backdrop onboard-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit">
          <motion.div className="modal onboard" role="dialog" aria-modal="true" aria-labelledby="onboard-title" variants={dialog}>
            <header className="onboard-head">
              <span className="onboard-mark">
                <OortMark size={22} />
              </span>
              <span className="onboard-step">{t(step === 1 ? "onboard.step1" : "onboard.step2")}</span>
              <h2 id="onboard-title">{t(step === 1 ? "onboard.title" : "onboard.modelTitle")}</h2>
              <p>{t(step === 1 ? "onboard.subtitle" : "onboard.modelBody")}</p>
            </header>
            {step === 1 ? (
              <div className="onboard-choices" role="radiogroup" aria-labelledby="onboard-title">
                {CHOICES.map(({ mode, icon: Icon, title, body, tag, points }) => {
                  const on = pick === mode;
                  return (
                    <button key={mode} type="button" role="radio" aria-checked={on} className={`onboard-card ${on ? "on" : ""}`} onClick={() => setPick(mode)}>
                      <span className="onboard-card-top">
                        <span className="onboard-icon">
                          <Icon size={18} />
                        </span>
                        <span className="pill">{on ? t("onboard.selected") : t(tag)}</span>
                      </span>
                      <b>{t(title)}</b>
                      <span className="onboard-body">{t(body)}</span>
                      <ul>
                        {points.map((p) => (
                          <li key={p}>
                            <CheckIcon size={13} />
                            {t(p)}
                          </li>
                        ))}
                      </ul>
                    </button>
                  );
                })}
              </div>
            ) : null}
            <footer className="onboard-foot">
              <span className="muted">{t(step === 1 ? "onboard.safety" : "onboard.switchLater")}</span>
              {step === 1 ? (
                <button type="button" className="btn primary" onClick={choose}>
                  {t(pick === "everyday" ? "onboard.continueEveryday" : "onboard.continueWorkbench")}
                </button>
              ) : (
                <span className="onboard-actions">
                  <button type="button" className="btn ghost" onClick={() => setClosed(true)}>
                    {t("onboard.later")}
                  </button>
                  <button
                    type="button"
                    className="btn primary"
                    onClick={() => {
                      setClosed(true);
                      navigate("models", "new");
                    }}
                  >
                    {t("onboard.addModel")}
                  </button>
                </span>
              )}
            </footer>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
