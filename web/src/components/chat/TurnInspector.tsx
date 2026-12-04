import { useEffect, useState } from "react";
import { sessions } from "../../api";
import type { TurnUsage } from "../../api/types";
import { Modal } from "../common";
import { useI18n, useT } from "../../i18n";
import { formatTpsNumber, turnTokensPerSec } from "../../lib/tokensPerSec";

/** One prefix hash and whether it matches the call before. */
function Hash({ label, now, prev, first }: { label: string; now: string; prev?: string; first: boolean }) {
  const t = useT();
  const changed = prev !== undefined && prev !== now;
  // A new message list is expected every call; a new system prompt or tool list breaks the cache.
  const state = first || prev === undefined ? "none" : !changed ? "ok" : label === "messages" ? "muted" : "error";
  const text = first ? t("turn.firstCall") : prev === undefined ? "—" : changed ? t("turn.changed") : t("turn.same");
  return (
    <div className="ti-hash">
      <div className="ti-hash-id">
        <span>{label}</span>
        <code>{now}</code>
      </div>
      <span className={`ti-hash-state ${state}`} title={changed ? t("turn.changedHint") : undefined}>
        {state !== "none" && <i aria-hidden="true" />}
        {text}
      </span>
    </div>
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
  const first = turn.turn === 1;
  return (
    <Modal
      title={
        <span className="ti-title">
          <span>{t("turn.title", { turn: turn.turn, seq: turn.seq })}</span>
          {req && (
            <span className="ti-model mono" title={t("turn.model")}>
              {req.model ?? t("turn.clientDefault")}
            </span>
          )}
        </span>
      }
      onClose={onClose}
    >
      <div className="ti-metrics">
        <div>
          <span>{t("insp.ttft")}</span>
          <b>{fmt.ms(turn.ttft_ms)}</b>
        </div>
        <div>
          <span>{t("insp.total")}</span>
          <b>{fmt.ms(turn.latency_ms)}</b>
        </div>
        <div title={turn.server_tool_calls ? t("turn.speedServerToolHint") : undefined}>
          <span>{t("turn.speed")}</span>
          <b>{tps != null ? `${formatTpsNumber(tps, fmt.number)} t/s` : "—"}</b>
        </div>
        <div>
          <span>{t("turn.cacheHit")}</span>
          <b className={turn.cache_hit_rate > 0.5 ? "good" : "bad"}>{fmt.percent(turn.cache_hit_rate)}</b>
        </div>
      </div>
      {prefixBroken && <div className="warning">{t("turn.prefixBroken")}</div>}
      <div className="ti-cols">
        <section className="ti-section">
          <h4>{t("turn.tokens")}</h4>
          <dl className="ti-list">
            <div>
              <dt>{t("turn.promptTokens")}</dt>
              <dd>{fmt.number(turn.prompt_tokens)}</dd>
            </div>
            <div>
              <dt>{t("turn.inputReported")}</dt>
              <dd>{fmt.number(turn.input_tokens)}</dd>
            </div>
            <div>
              <dt>{t("turn.cacheRW")}</dt>
              <dd>
                {fmt.number(turn.cache_read_tokens)} / {fmt.number(turn.cache_creation_tokens)}
              </dd>
            </div>
            <div>
              <dt>{t("turn.outputTokens")}</dt>
              <dd>{fmt.number(turn.output_tokens)}</dd>
            </div>
            {turn.server_tool_calls ? (
              <div>
                <dt>{t("turn.serverToolCalls")}</dt>
                <dd>×{fmt.number(turn.server_tool_calls)}</dd>
              </div>
            ) : null}
          </dl>
        </section>
        <section className="ti-section">
          <h4>{t("turn.request")}</h4>
          {req ? (
            <dl className="ti-list">
              <div>
                <dt>{t("turn.messagesTools")}</dt>
                <dd>
                  {req.messages} / {req.tools}
                </dd>
              </div>
              <div>
                <dt>{t("turn.size")}</dt>
                <dd>{fmt.number(req.bytes / 1024, { maximumFractionDigits: 1 })} KiB</dd>
              </div>
              <div>
                <dt>max_tokens</dt>
                <dd className={req.max_tokens == null ? "muted" : undefined}>{req.max_tokens ?? "—"}</dd>
              </div>
              <div>
                <dt>{t("turn.breakpoints")}</dt>
                <dd className="ti-breakpoints">
                  {req.breakpoints.map((b) => (b.type === "after_message" ? `#${b.index ?? 0}` : "tools+system")).join(" · ") || "—"}
                </dd>
              </div>
            </dl>
          ) : (
            <p className="muted ti-none">{t("turn.noSnapshot")}</p>
          )}
        </section>
      </div>
      {turn.server_tool_calls ? <div className="turn-note">{t("debug.serverToolCumulative", { n: turn.server_tool_calls })}</div> : null}
      {req && (
        <section className="ti-section">
          <h4>{t("turn.fingerprints")}</h4>
          <div className="ti-hashes">
            <Hash label="system" first={first} now={req.hash.system} prev={prev?.request?.hash.system} />
            <Hash label="tools" first={first} now={req.hash.tools} prev={prev?.request?.hash.tools} />
            <Hash label="messages" first={first} now={req.hash.messages} prev={prev?.request?.hash.messages} />
          </div>
        </section>
      )}
    </Modal>
  );
}
