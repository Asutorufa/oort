import { useEffect, useLayoutEffect, useState } from "react";
import { DONE_MS, dwellLeft, type Mood, type Run } from "../lib/botStage";

/** The mood to show: `now`, with `done` for a while after a run that ended well before the eyes of the user. */
export function useBotMood(now: Mood, run: Run): Mood {
  const [seen, setSeen] = useState(run.completed);
  const [shown, setShown] = useState({ mood: now, since: 0 });
  const fresh = run.completed > seen;
  useEffect(() => {
    if (!fresh) return;
    const timer = setTimeout(() => setSeen(run.completed), DONE_MS);
    return () => clearTimeout(timer);
  }, [fresh, run.completed]);
  // The next run ends it: stopping that one must not bring it back.
  useEffect(() => {
    if (run.open) setSeen(run.completed);
  }, [run.open, run.completed]);

  const mood = now === "idle" && fresh && !run.open ? "done" : now;
  useLayoutEffect(() => {
    if (mood === shown.mood) return;
    const put = () => setShown({ mood, since: Date.now() });
    const left = dwellLeft(shown.mood, mood, shown.since, Date.now());
    if (!left) return put();
    const timer = setTimeout(put, left);
    return () => clearTimeout(timer);
  }, [mood, shown]);
  return shown.mood;
}
