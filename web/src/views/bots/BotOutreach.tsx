import { useState } from "react";
import { proactive, type FollowUp, type Proactive, type ProactiveChat, type ProactiveRun, type ProactiveSettings } from "../../api/proactive";
import type { Preset } from "../../api/types";
import { GlobeIcon, PinIcon } from "../../brand/Icons";
import { ErrorBar } from "../../components/common";
import { Switch } from "../../components/ui";
import { href } from "../../hooks/useHashRoute";
import { useResource } from "../../hooks/useResource";
import { useI18n, useT } from "../../i18n";
import { usd, zoned } from "../../lib/cadence";
import { chatId, chatName, pinnedChat, shownChats } from "../../lib/outreachChats";
import { AuField, AuPill, BudgetInput, CommitInput, CommitText, NumberInput, useChange, ZoneSelect } from "../automation/kit";

/** Runs shown; the server keeps more. */
const SHOWN = 6;

/**
 * Whether and when the bot writes to a chat first, in a messaging app or the web UI (#293). Unlike the rest of the
 * editor this is not part of the bot's form: every change is saved at once.
 */
export function BotOutreach({ bot }: { bot: Preset }) {
  const { t, fmt } = useI18n();
  const { data, error, reload } = useResource<Proactive>(() => proactive.get(bot.id), 30_000);
  const change = useChange(reload);
  const save = (patch: Partial<ProactiveSettings>) => change(() => proactive.update(bot.id, patch));
  if (!data) return error ? <ErrorBar error={error} onDismiss={() => void reload()} /> : null;
  const s = data.settings;
  // The first time, in the time zone of who switches something on.
  const here = data.configured ? undefined : Intl.DateTimeFormat().resolvedOptions().timeZone;
  const zone = here ? { timezone: here } : {};
  // Both count for writing first and for the night, whichever of the two is on.
  const zoneField = (
    <AuField label={t("outreach.zone")}>
      <ZoneSelect value={s.timezone} onChange={(timezone) => void save({ timezone })} />
    </AuField>
  );
  const budgetField = (
    <AuField label={t("outreach.budget")}>
      <BudgetInput value={s.daily_budget_usd} onCommit={(daily_budget_usd) => save({ daily_budget_usd })} />
    </AuField>
  );
  return (
    <section className="ev-card bot-outreach">
      <h4>{t("outreach.title")}</h4>
      <Switch size="sm" label={t("outreach.enable")} description={t("outreach.enableHint")} checked={s.enabled} onChange={(enabled) => void save({ ...zone, enabled })} />
      {s.enabled && (
        <>
          {zoneField}
          <AuField label={t("outreach.quiet")}>
            <CommitInput label={t("outreach.quiet")} value={s.quiet_hours ?? ""} placeholder={t("outreach.quietNone")} onCommit={(v) => save({ quiet_hours: v || null })} />
          </AuField>
          <div className="bot-outreach-pair">
            <AuField label={t("outreach.dailyLimit")}>
              <NumberInput label={t("outreach.dailyLimit")} value={s.daily_limit} suffix={t("outreach.messages")} onCommit={(daily_limit) => save({ daily_limit })} />
            </AuField>
            <AuField label={t("outreach.maxUnanswered")}>
              <NumberInput label={t("outreach.maxUnanswered")} value={s.max_unanswered} suffix={t("outreach.messages")} onCommit={(max_unanswered) => save({ max_unanswered })} />
            </AuField>
            <AuField label={t("outreach.cooldown")}>
              <NumberInput label={t("outreach.cooldown")} min={0} value={Math.round(s.cooldown_secs / 60)} suffix={t("outreach.minutes")} onCommit={(m) => save({ cooldown_secs: m * 60 })} />
            </AuField>
            {budgetField}
          </div>
          <AuField label={t("outreach.heartbeats")} note={data.next_heartbeat_at !== null && <small className="muted">{t("outreach.nextLook", { when: fmt.relative(data.next_heartbeat_at) })}</small>}>
            <NumberInput label={t("outreach.heartbeats")} min={0} value={s.heartbeats_per_day} suffix={t("outreach.times")} onCommit={(heartbeats_per_day) => save({ heartbeats_per_day })} />
          </AuField>
          <p className="muted">{t("outreach.heartbeatsHint")}</p>
          <AuField label={t("outreach.scratchpad")}>
            <CommitText clearable label={t("outreach.scratchpad")} value={data.scratchpad} onCommit={(text) => void change(() => proactive.scratchpad(bot.id, text))} />
          </AuField>
          <p className="muted">{t("outreach.scratchpadHint")}</p>
          <p className="muted">{t("outreach.today", { sent: data.sent_today, cost: usd(data.spent_today_usd) })}</p>
          <Chats data={data} onAllow={(c, on) => void change(() => proactive.mute(bot.id, c, !on))} onPin={(c) => void change(() => proactive.pin(bot.id, c))} />
        </>
      )}
      <Switch
        size="sm"
        label={t("outreach.dreaming")}
        description={`${t("outreach.dreamingHint")}${data.next_dream_at !== null ? ` ${t("outreach.nextDream", { when: fmt.relative(data.next_dream_at) })}` : ""}`}
        checked={s.dreaming}
        onChange={(dreaming) => void save({ ...zone, dreaming })}
      />
      {s.dreaming && !s.enabled && (
        <>
          {zoneField}
          {budgetField}
        </>
      )}
      {data.followups.length > 0 && (
        <>
          <h4>{t("outreach.followups")}</h4>
          <ul className="bot-outreach-runs">
            {data.followups.map((f) => (
              <FollowUpRow key={f.id} followup={f} zone={s.timezone} onCancel={() => void change(() => proactive.cancel(bot.id, f.id))} />
            ))}
          </ul>
        </>
      )}
      {data.runs.length > 0 && (
        <>
          <h4>{t("outreach.history")}</h4>
          <ul className="bot-outreach-runs">
            {data.runs.slice(0, SHOWN).map((r) => (
              <RunRow key={r.id} run={r} zone={s.timezone} />
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

function Chats({ data, onAllow, onPin }: { data: Proactive; onAllow: (c: ProactiveChat, on: boolean) => void; onPin: (c: ProactiveChat | null) => void }) {
  const t = useT();
  const [all, setAll] = useState(false);
  const pinned = pinnedChat(data.settings);
  const isPinned = (c: ProactiveChat) => pinned !== null && chatId(c) === chatId(pinned);
  const shown = shownChats(data.chats, pinned, all);
  return (
    <>
      <h4>{t("outreach.chats")}</h4>
      {data.chats.length === 0 ? <p className="muted">{t("outreach.noChats")}</p> : <p className="muted">{t("outreach.pinHint")}</p>}
      {pinned && !data.chats.some(isPinned) && (
        <div className="bot-outreach-foot">
          <small>{t("outreach.pinClosed")}</small>
          <PinButton on onClick={() => onPin(null)} />
        </div>
      )}
      {shown.map((c) => (
        <ChatRow key={chatId(c)} chat={c} pinned={isPinned(c)} onAllow={(on) => onAllow(c, on)} onPin={(on) => onPin(on ? c : null)} />
      ))}
      {shown.length < data.chats.length && (
        <button type="button" className="btn small ghost" onClick={() => setAll(true)}>
          {t("outreach.showAll", { n: data.chats.length })}
        </button>
      )}
    </>
  );
}

function PinButton({ on, chat, onClick }: { on: boolean; chat?: string; onClick: () => void }) {
  const t = useT();
  return (
    <button type="button" className="btn small ghost" onClick={onClick} aria-label={chat && t(on ? "outreach.unpinChat" : "outreach.pinChat", { chat })}>
      <PinIcon size={14} />
      {t(on ? "outreach.unpin" : "outreach.pin")}
    </button>
  );
}

function ChatRow({ chat, pinned, onAllow, onPin }: { chat: ProactiveChat; pinned: boolean; onAllow: (on: boolean) => void; onPin: (on: boolean) => void }) {
  const { t, fmt } = useI18n();
  const name = chatName(chat, t("outreach.untitled"));
  const label = (
    <span className="bot-outreach-name">
      <AuPill tone="plain">
        {chat.is_web && <GlobeIcon size={12} />}
        {chat.is_web ? t("outreach.web") : chat.channel}
      </AuPill>
      {chat.is_web ? <a href={href("chat", chat.session_id)}>{name}</a> : name}
      {pinned && <AuPill>{t("outreach.pinned")}</AuPill>}
    </span>
  );
  // One that was chosen can always be let go again.
  const foot = (chat.open || pinned) && (
    <div className="bot-outreach-foot">
      {pinned && !chat.open && <small>{t("outreach.pinClosed")}</small>}
      <PinButton on={pinned} chat={name} onClick={() => onPin(!pinned)} />
    </div>
  );
  if (!chat.is_direct) {
    return (
      <div className="bot-outreach-chat">
        {label}
        <small>{chat.is_direct === null ? t("outreach.directUnknownHint") : t("outreach.group")}</small>
        {foot}
      </div>
    );
  }
  const about = [chat.last_sent_at !== null && t("outreach.lastSent", { when: fmt.relative(chat.last_sent_at) }), chat.unanswered > 0 && t("outreach.unanswered", { n: chat.unanswered })];
  return (
    <div className="bot-outreach-chat">
      <div className="bot-outreach-allow">
        <div>
          {label}
          {about.some(Boolean) && <small>{about.filter(Boolean).join(" · ")}</small>}
        </div>
        <Switch size="sm" ariaLabel={t("outreach.allow", { chat: name })} checked={!chat.muted} onChange={onAllow} />
      </div>
      {foot}
    </div>
  );
}

/** `Dec 24, 18:30` where the bot is. */
function At({ ms, zone }: { ms: number; zone: string }) {
  const { locale } = useI18n();
  const iso = new Date(ms).toISOString();
  return <time dateTime={iso}>{zoned(iso, zone, locale, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })}</time>;
}

function FollowUpRow({ followup, zone, onCancel }: { followup: FollowUp; zone: string; onCancel: () => void }) {
  const t = useT();
  return (
    <li>
      <div>
        <At ms={followup.next_at} zone={zone} />
        {followup.reason && <AuPill tone="plain">{t("outreach.postponed")}</AuPill>}
        <button type="button" className="btn small ghost" onClick={onCancel} aria-label={t("outreach.cancelFollowup", { intent: followup.intent })}>
          {t("common.cancel")}
        </button>
      </div>
      <p title={followup.reason ?? undefined}>{followup.intent}</p>
    </li>
  );
}

const TONES = { running: "plain", sent: "accent", silent: "plain", done: "plain", error: "danger", cancelled: "warn" } as const;

function RunRow({ run, zone }: { run: ProactiveRun; zone: string }) {
  const t = useT();
  const text = run.sent_at !== null ? run.text : run.detail;
  return (
    <li>
      <div>
        <AuPill tone={TONES[run.status]}>{t(`outreach.status.${run.status}`)}</AuPill>
        <span>{t(`outreach.kind.${run.kind}`)}</span>
        <At ms={run.started_at} zone={zone} />
        {run.session_id && <a href={href("chat", run.session_id)}>{t("outreach.openSession")}</a>}
      </div>
      {text && <p>{text}</p>}
    </li>
  );
}
