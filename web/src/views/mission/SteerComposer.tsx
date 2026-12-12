import { useState } from "react";
import { sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import { useT } from "../../i18n";
import { backendLabel, useAction } from "./shared";

/** The drawer's docked composer: steers a running turn, or sends a follow-up. */
export function SteerComposer({ c, onError, reload }: { c: MissionSessionCard; onError: (m: string) => void; reload: () => void }) {
  const t = useT();
  const { busy, run } = useAction(onError);
  const [text, setText] = useState("");
  const running = c.status === "running";
  const backend = backendLabel(t, c);
  return (
    <form
      className="mc-steer"
      onSubmit={(e) => {
        e.preventDefault();
        const body = text.trim();
        if (!body || busy) return;
        run(async () => {
          await sessions.input(c.session_id, { type: "steer", text: body });
          setText("");
          reload();
        });
      }}
    >
      <div className="mc-steer-dock">
        <div className="mc-steer-meta mono">
          <label htmlFor="mc-steer-input" className="mc-ellipsis">
            {t(running ? "mc.drawer.steerLabel" : "mc.drawer.followUpLabel", { backend })}
          </label>
          <span>{t("mc.queued", { count: c.queued_steers })}</span>
        </div>
        <div className="mc-steer-line">
          <input id="mc-steer-input" value={text} placeholder={t("mc.drawer.steerPlaceholder")} autoComplete="off" onChange={(e) => setText(e.target.value)} />
          <button type="submit" className="mc-btn primary sm" disabled={busy || !text.trim()}>
            {t(running ? "mc.drawer.sendSteer" : "mc.drawer.send")}
          </button>
        </div>
      </div>
    </form>
  );
}
