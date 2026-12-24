import { AnimatePresence, motion, useReducedMotion, type Variants } from "motion/react";
import { useEffect, useState } from "react";
import { providers } from "../../api";
import { ArrowLeftIcon, CheckIcon, SparkIcon, TerminalIcon } from "../../brand/Icons";
import { OortMark } from "../../brand/OortMark";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { fadeSlow, modalBackdrop, modalCard, tap, unfold } from "../../lib/motion";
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

/** Step 1 ↔ step 2: the content slides a few pixels the way the steps go while the card's height follows. */
const stepSwap = (dir: 1 | -1): Variants => ({
  hidden: { opacity: 0, x: 12 * dir },
  shown: { opacity: 1, x: 0, transition: fadeSlow },
  exit: { opacity: 0, x: -8 * dir, transition: { duration: 0.12 } },
});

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
  // Once a choice is made the dialog stays up through step 2 and back, whatever the mode is now.
  const [engaged, setEngaged] = useState(false);
  const reduced = useReducedMotion() ?? false;
  const swap = stepSwap(step === 2 ? 1 : -1);

  useEffect(() => {
    providers
      .list()
      .then((l) => setProviderCount(l.length))
      .catch(() => setProviderCount(null));
  }, []);

  const open = !closed && (engaged || needsOnboarding(ui, ui.loaded, providerCount));
  const choose = () => {
    setUiMode(pick);
    setEngaged(true);
    setStep(2);
  };

  return (
    <AnimatePresence>
      {open && (
        <motion.div key="first-run" className="modal-backdrop onboard-backdrop" variants={modalBackdrop} initial="hidden" animate="shown" exit="exit">
          <motion.div className="modal onboard" role="dialog" aria-modal="true" aria-labelledby="onboard-title" variants={modalCard} layout={!reduced} transition={{ layout: unfold }}>
            <AnimatePresence mode="wait" initial={false}>
            <motion.div key={step} className="onboard-step-body" variants={reduced ? undefined : swap} initial="hidden" animate="shown" exit="exit">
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
                    <motion.button key={mode} type="button" role="radio" aria-checked={on} className={`onboard-card ${on ? "on" : ""}`} whileTap={tap} onClick={() => setPick(mode)}>
                      <span className="onboard-card-top">
                        <span className="onboard-icon">
                          <Icon size={18} />
                        </span>
                        <span className={`pill ${on ? "accent" : ""}`}>
                          {on && <CheckIcon size={11} />}
                          {on ? t("onboard.selected") : t(tag)}
                        </span>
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
                    </motion.button>
                  );
                })}
              </div>
            ) : null}
            </motion.div>
            </AnimatePresence>
            <footer className="onboard-foot">
              <span className="muted">{t(step === 1 ? "onboard.safety" : "onboard.switchLater")}</span>
              {step === 1 ? (
                <motion.button type="button" className="btn primary" whileTap={tap} onClick={choose}>
                  {t(pick === "everyday" ? "onboard.continueEveryday" : "onboard.continueWorkbench")}
                </motion.button>
              ) : (
                <span className="onboard-actions">
                  <button type="button" className="btn ghost" onClick={() => setStep(1)}>
                    <ArrowLeftIcon size={14} />
                    {t("common.back")}
                  </button>
                  <button type="button" className="btn ghost" onClick={() => setClosed(true)}>
                    {t("onboard.later")}
                  </button>
                  <motion.button
                    type="button"
                    className="btn primary"
                    whileTap={tap}
                    onClick={() => {
                      setClosed(true);
                      navigate("models", "new");
                    }}
                  >
                    {t("onboard.addModel")}
                  </motion.button>
                </span>
              )}
            </footer>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
