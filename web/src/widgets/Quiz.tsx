import { motion } from "motion/react";
import { useContext, useState } from "react";
import { CheckIcon } from "../brand/Icons";
import { useT } from "../i18n";
import { enter, fadeSlow, tap } from "../lib/motion";
import { Inline } from "./Inline";
import type { WidgetProps } from "./protocol";
import { grade, isCorrect, questionsOf, type QuizResult } from "./quizModel";
import { isObj } from "./spec";
import { Done, StaticContext, WidgetCard } from "./WidgetCard";

const asResult = (v: unknown): QuizResult | null =>
  isObj(v) && typeof v.score === "number" && typeof v.total === "number" && Array.isArray(v.answers) ? (v as unknown as QuizResult) : null;

/** Every question of a picture of the card, without giving the answers away. */
function AllQuestions({ spec }: WidgetProps) {
  const t = useT();
  return (
    <WidgetCard title={spec.title} kind="quiz">
      <div className="wcolumns wstack">
        {questionsOf(spec.data.questions).map((q, i) => (
          <fieldset key={i} className="quiz-question">
            <legend>
              {i + 1}. <Inline text={q.prompt} />
            </legend>
            {q.multiple && <p className="muted quiz-hint">{t("widget.quizMultiple")}</p>}
            {q.options.map((o, n) => (
              <div key={n} className="quiz-option">
                <span className={`quiz-box ${q.multiple ? "square" : ""}`} />
                <span>
                  <Inline text={o.text} />
                </span>
              </div>
            ))}
          </fieldset>
        ))}
      </div>
    </WidgetCard>
  );
}

export function Quiz(props: WidgetProps) {
  return useContext(StaticContext) ? <AllQuestions {...props} /> : <LiveQuiz {...props} />;
}

/** Answers are checked here; the agent hears about the whole round once, when it is finished. */
function LiveQuiz({ id, spec, response, actions, disabled, streaming }: WidgetProps) {
  const questions = questionsOf(spec.data.questions);
  const [at, setAt] = useState(0);
  const [chosen, setChosen] = useState<number[][]>([]);
  const [checked, setChecked] = useState(false);
  const [retaking, setRetaking] = useState(false);
  const [finished, setFinished] = useState<QuizResult | null>(null);
  const [sending, setSending] = useState(false);
  const t = useT();

  const result = finished ?? (retaking ? null : asResult(response?.payload));
  const q = questions[at];
  const picked = chosen[at] ?? [];
  const last = at === questions.length - 1;

  const pick = (n: number) => {
    const next = !q.multiple ? [n] : picked.includes(n) ? picked.filter((x) => x !== n) : [...picked, n].sort((a, b) => a - b);
    setChosen((all) => {
      const copy = [...all];
      copy[at] = next;
      return copy;
    });
  };

  const finish = async () => {
    const out = grade(questions, chosen);
    setSending(true);
    try {
      await actions.respond(id, "quiz", out);
      setFinished(out);
    } finally {
      setSending(false);
    }
  };

  const retry = () => {
    setAt(0);
    setChosen([]);
    setChecked(false);
    setFinished(null);
    setRetaking(true);
  };

  if (result)
    return (
      <WidgetCard title={spec.title} kind="quiz" status={<Done>{t("widget.submitted")}</Done>}>
        <p className="quiz-score">{t("widget.quizScore", { score: result.score, total: result.total })}</p>
        <ul className="quiz-review">
          {result.answers.map((a, i) => (
            <li key={i} className={a.correct ? "right" : "wrong"}>
              <span className="quiz-mark" aria-label={t(a.correct ? "widget.quizCorrect" : "widget.quizWrong")}>
                {a.correct ? "✓" : "✕"}
              </span>
              <span>
                <Inline text={String(a.question)} />
                <span className="muted">
                  {" "}
                  <Inline text={Array.isArray(a.selected) ? a.selected.join(", ") : ""} />
                </span>
              </span>
            </li>
          ))}
        </ul>
        <div className="wactions">
          <button type="button" className="btn small" onClick={retry}>
            {t("widget.quizRetry")}
          </button>
        </div>
      </WidgetCard>
    );

  return (
    <WidgetCard title={spec.title} kind="quiz" status={questions.length > 0 ? <span className="muted wstep-count">{t("widget.quizProgress", { n: at + 1, total: questions.length })}</span> : undefined}>
      {q && (
        <motion.fieldset key={at} className="quiz-question" variants={enter} initial={at === 0 ? false : "hidden"} animate="shown">
          <legend>
            <Inline text={q.prompt} />
          </legend>
          {q.multiple && <p className="muted quiz-hint">{t("widget.quizMultiple")}</p>}
          {q.options.map((o, n) => {
            const on = picked.includes(n);
            const right = q.answer.includes(n);
            const state = !checked ? (on ? "on" : "") : right ? "right" : on ? "wrong" : "";
            return (
              <div key={n}>
                <motion.button whileTap={tap} animate={checked && on && !right ? { x: [0, -4, 4, -2, 0] } : { x: 0 }} transition={fadeSlow} type="button" role={q.multiple ? "checkbox" : "radio"} aria-checked={on} className={`quiz-option ${state}`} disabled={checked || streaming} onClick={() => pick(n)}>
                  <span className={`quiz-box ${q.multiple ? "square" : ""}`}>{checked && right ? <CheckIcon size={11} /> : null}</span>
                  <span>
                    <Inline text={o.text} />
                  </span>
                </motion.button>
                {checked && (on || right) && o.explanation && <motion.p className="quiz-why" variants={enter} initial="hidden" animate="shown">
                    <Inline text={o.explanation} />
                  </motion.p>}
              </div>
            );
          })}
        </motion.fieldset>
      )}
      {checked && q && (
        <motion.div className={`quiz-verdict ${isCorrect(q, picked) ? "right" : "wrong"}`} role="status" variants={enter} initial="hidden" animate="shown">
          <strong>{t(isCorrect(q, picked) ? "widget.quizCorrect" : "widget.quizWrong")}</strong>
          {q.explanation && (
            <span>
              {" "}
              <Inline text={q.explanation} />
            </span>
          )}
        </motion.div>
      )}
      <div className="wactions">
        {!checked ? (
          <button type="button" className="btn primary small" disabled={!picked.length || streaming} onClick={() => setChecked(true)}>
            {t("widget.quizCheck")}
          </button>
        ) : last ? (
          <button type="button" className="btn primary small" disabled={disabled || sending} onClick={() => void finish()}>
            {sending ? t("widget.sending") : t("widget.quizFinish")}
          </button>
        ) : (
          <button
            type="button"
            className="btn primary small"
            onClick={() => {
              setAt(at + 1);
              setChecked(false);
            }}
          >
            {t("widget.quizNext")}
          </button>
        )}
      </div>
    </WidgetCard>
  );
}
