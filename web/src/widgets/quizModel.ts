/** The questions of a `quiz` and how a set of choices scores. */
import { isObj, list, str } from "./spec";

export interface Question {
  prompt: string;
  options: { text: string; explanation: string }[];
  answer: number[];
  multiple: boolean;
  explanation: string;
}

export function questionsOf(raw: unknown): Question[] {
  return list<{ prompt: string; options: unknown; answer: unknown; explanation?: unknown }>(raw, "prompt", "options").map((q) => ({
    prompt: str(q.prompt),
    options: (Array.isArray(q.options) ? q.options : []).map((o) => (isObj(o) ? { text: str(o.text), explanation: str(o.explanation) } : { text: str(o), explanation: "" })),
    answer: (Array.isArray(q.answer) ? q.answer : [q.answer]).filter((n): n is number => typeof n === "number"),
    multiple: Array.isArray(q.answer),
    explanation: str(q.explanation),
  }));
}

export const isCorrect = (q: Question, chosen: number[]) => chosen.length === q.answer.length && q.answer.every((a) => chosen.includes(a));

export interface QuizResult {
  score: number;
  total: number;
  answers: { question: string; selected: string[]; correct: boolean }[];
}

export function grade(questions: Question[], chosen: number[][]): QuizResult {
  const answers = questions.map((q, i) => ({
    question: q.prompt,
    selected: (chosen[i] ?? []).map((n) => q.options[n]?.text ?? ""),
    correct: isCorrect(q, chosen[i] ?? []),
  }));
  return { score: answers.filter((a) => a.correct).length, total: questions.length, answers };
}
