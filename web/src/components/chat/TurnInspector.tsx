import { useEffect, useState } from "react";
import { sessions } from "../../api";
import type { TurnUsage } from "../../api/types";
import { Badge, Modal } from "../common";
import { useI18n, useT } from "../../i18n";
import { formatTpsNumber, turnTokensPerSec } from "../../lib/tokensPerSec";

function Hash({ label, now, prev, first }: { label: string; now: string; prev?: string; first: boolean }) {
  const t = useT();
  const changed = prev !== undefined && prev !== now;
  return (
    <tr>
      <td>{label}</td>
      <td>
        <code>{now}</code>{" "}
        {first ? (
          <span className="muted">{t("turn.firstCall")}</span>
        ) : prev === undefined ? (
          <span className="muted">—</span>
        ) : changed ? (
          <Badge tone={label === "messages" ? "muted" : "error"} title={t("turn.changedHint")}>
            {t("turn.changed")}
          </Badge>
        ) : (
          <Badge tone="ok">{t("turn.same")}</Badge>
        )}
      </td>
    </tr>
  );
}

/**
 * `TurnInspector` for a call of this chat. The call before it, which it is compared with, may
 * be older than the part of the history held.
 */
export function SessionTurnInspector({ sessionId, turn, held, onClose }: { sessionId: string; turn: TurnUsage; held: TurnUsage[]; onClose: () => void }) {
  const wanted = turn.turn - 1;
  const [fetched, setFetched] = useState<TurnUsage>();
  const prev = held.find((c) => c.turn === wanted) ?? (fetched?.turn === wanted ? fetched : undefined);
  const missing = wanted > 0 && !prev;
  useEffect(() => {
    if (!missing) return;
    let live = true;
    // Without it the dialog only leaves the comparison out.
    sessions.get(sessionId).then(
      (d) => live && setFetched(d.usage.per_turn.find((c) => c.turn === wanted)),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [sessionId, wanted, missing]);
  return <TurnInspector turn={turn} prev={prev} onClose={onClose} />;
}

/** Per-call debug info: latency, tokens, cache and what the request looked like. */
export function TurnInspector({ turn, prev, onClose }: { turn: TurnUsage; prev?: TurnUsage; onClose: () => void }) {
  const req = turn.request;
  const { t, fmt } = useI18n();
  const tps = turnTokensPerSec(turn);
  const prefixBroken =
    req && prev?.request && (req.hash.system !== prev.request.hash.system || req.hash.tools !== prev.request.hash.tools);
  return (
    <Modal title={t("turn.title", { turn: turn.turn, seq: turn.seq })} onClose={onClose}>
      <div className="stats">
        <div className="stat">
          <span className="muted">{t("insp.ttft")}</span>
          <b>{fmt.ms(turn.ttft_ms)}</b>
        </div>
        <div className="stat">
          <span className="muted">{t("insp.total")}</span>
          <b>{fmt.ms(turn.latency_ms)}</b>
        </div>
        <div className="stat" title={turn.server_tool_calls ? t("turn.speedServerToolHint") : undefined}>
          <span className="muted">{t("turn.speed")}</span>
          <b>{tps != null ? `${formatTpsNumber(tps, fmt.number)} tok/s` : "—"}</b>
        </div>
        <div className="stat">
          <span className="muted">{t("turn.cacheHit")}</span>
          <b className={turn.cache_hit_rate > 0.5 ? "good" : "bad"}>{fmt.percent(turn.cache_hit_rate)}</b>
        </div>
      </div>
      <table className="kv">
        <tbody>
          <tr>
            <td>{t("turn.promptTokens")}</td>
            <td>{fmt.number(turn.prompt_tokens)}</td>
          </tr>
          <tr>
            <td>{t("turn.inputReported")}</td>
            <td>{fmt.number(turn.input_tokens)}</td>
          </tr>
          <tr>
            <td>{t("turn.cacheRW")}</td>
            <td>
              {fmt.number(turn.cache_read_tokens)} / {fmt.number(turn.cache_creation_tokens)}
            </td>
          </tr>
          <tr>
            <td>{t("turn.outputTokens")}</td>
            <td>{fmt.number(turn.output_tokens)}</td>
          </tr>
          {turn.server_tool_calls ? (
            <tr>
              <td>{t("turn.serverToolCalls")}</td>
              <td>×{fmt.number(turn.server_tool_calls)}</td>
            </tr>
          ) : null}
        </tbody>
      </table>
      {turn.server_tool_calls ? (
        <div className="turn-note">{t("debug.serverToolCumulative", { n: turn.server_tool_calls })}</div>
      ) : null}
      <h4>{t("turn.request")}</h4>
      {req ? (
        <>
          {prefixBroken && (
            <div className="warning">{t("turn.prefixBroken")}</div>
          )}
          <table className="kv">
            <tbody>
              <tr>
                <td>{t("turn.model")}</td>
                <td>{req.model ?? t("turn.clientDefault")}</td>
              </tr>
              <tr>
                <td>{t("turn.messagesTools")}</td>
                <td>
                  {req.messages} / {req.tools}
                </td>
              </tr>
              <tr>
                <td>{t("turn.size")}</td>
                <td>{fmt.number(req.bytes / 1024, { maximumFractionDigits: 1 })} KiB</td>
              </tr>
              <tr>
                <td>max_tokens</td>
                <td>{req.max_tokens ?? "—"}</td>
              </tr>
              <tr>
                <td>{t("turn.breakpoints")}</td>
                <td>
                  {req.breakpoints.map((b, i) => (
                    <code key={i} className="chip">
                      {b.type === "after_message" ? t("turn.after", { index: b.index ?? 0 }) : "tools+system"}
                    </code>
                  ))}
                </td>
              </tr>
              <Hash label="system" first={turn.turn === 1} now={req.hash.system} prev={prev?.request?.hash.system} />
              <Hash label="tools" first={turn.turn === 1} now={req.hash.tools} prev={prev?.request?.hash.tools} />
              <Hash label="messages" first={turn.turn === 1} now={req.hash.messages} prev={prev?.request?.hash.messages} />
            </tbody>
          </table>
        </>
      ) : (
        <div className="muted">{t("turn.noSnapshot")}</div>
      )}
    </Modal>
  );
}
