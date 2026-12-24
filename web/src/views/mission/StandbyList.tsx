import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { MouseEvent } from "react";
import type { MissionSessionCard } from "../../api/missionControl";
import { ArchiveIcon, TrashIcon } from "../../brand/Icons";
import { Checkbox, SegmentedControl } from "../../components/ui/controls";
import { useT } from "../../i18n";
import { formatCost } from "../../lib/missionBoard";
import { isCasual, type Scope } from "../../lib/missionFocus";
import { collapse, instantCollapse } from "../../lib/motion";
import { Age, Count, Fold, layoutTransition } from "./motion";
import { Diffstat, Place } from "./Place";
import { backendLabel, type CardActions } from "./shared";

export type Density = "standard" | "compact";

const stop = (e: MouseEvent) => e.stopPropagation();

interface RowProps {
  c: MissionSessionCard;
  projectName?: string;
  unread: boolean;
  current: boolean;
  selected: boolean;
  onSelect: (id: string, on: boolean) => void;
  onCursor: (id: string) => void;
  actions: CardActions;
  stacked: boolean;
  phone: boolean;
}

function Row({ c, projectName, unread, current, selected, onSelect, onCursor, actions, stacked, phone }: RowProps) {
  const t = useT();
  const id = c.session_id;
  const casual = isCasual(c);
  const title = c.title || t("mc.untitled");
  const cost = formatCost(c.metrics.cost_usd) ?? "$0.00";
  const check = (
    <span role="cell" className="mc-srow-check" onClick={stop}>
      <Checkbox checked={selected} onChange={(on) => onSelect(id, on)} ariaLabel={t("mc.list.select", { title })} />
    </span>
  );
  const name = (
    <span role="cell" className="mc-srow-title">
      <span className={`mc-dot ${c.status === "halted" ? "danger" : casual ? "" : "ok"}`} />
      <span className={`mc-ellipsis ${unread ? "unread" : ""}`} title={unread ? `${title} · ${t("mc.unread")}` : title}>
        {title}
      </span>
      {casual && <span className="mc-tag mono">{t("mc.list.casual")}</span>}
      {c.status === "halted" && <span className="mc-tag danger mono">{t("mc.col.halted")}</span>}
      {c.process_alive && <span className="mc-tag mono">{t("mc.sub.process_warm")}</span>}
    </span>
  );
  const open = (
    <button
      type="button"
      className="mc-open"
      aria-label={phone ? `${t("mc.action.open")} ${title}` : undefined}
      onClick={(e) => {
        e.stopPropagation();
        actions.openChat(id);
      }}
    >
      {phone ? "↗" : t("mc.action.open")}
    </button>
  );
  return (
    <div
      role="row"
      data-mc-row={id}
      tabIndex={0}
      className={`mc-srow ${stacked ? "is-stacked" : ""} ${current ? "current" : ""} ${selected ? "selected" : ""}`}
      onFocus={(e) => e.target === e.currentTarget && onCursor(id)}
      onClick={() => {
        onCursor(id);
        actions.inspect(id);
      }}
    >
      {check}
      {stacked ? (
        <div role="cell" className="mc-srow-lines">
          <div className="mc-srow-line">
            {name}
            <span className="mc-time mono">
              <Age at={c.updated_at} /> · {cost}
            </span>
          </div>
          <div className="mc-srow-line">
            <span className="mc-srow-sub mono">
              <Place c={c} projectName={projectName} />
              <span className="mc-ellipsis">{backendLabel(t, c)}</span>
              <Diffstat c={c} />
            </span>
            {open}
          </div>
        </div>
      ) : (
        <>
          {name}
          <span role="cell" className="mc-srow-place">
            <Place c={c} projectName={projectName} />
            <Diffstat c={c} />
          </span>
          <span role="cell" className="mc-srow-runtime">
            <span className="mc-pill neutral mono mc-truncate" title={backendLabel(t, c)}>
              {backendLabel(t, c)}
            </span>
          </span>
          <span role="cell" className="mc-time mono num">
            <Age at={c.updated_at} />
          </span>
          <span role="cell" className="mc-srow-cost mono num">
            {cost}
          </span>
          <span role="cell" className="num">
            {open}
          </span>
        </>
      )}
    </div>
  );
}

/** Lower zone: sessions at rest in one dense list, with scopes, multi-select and bulk cleanup. */
export function StandbyList({
  cards,
  total,
  more,
  onMore,
  scope,
  onScope,
  density,
  onDensity,
  selected,
  onSelected,
  cursor,
  onCursor,
  unread,
  projectName,
  actions,
  busy,
  onArchive,
  onDelete,
  stacked,
  phone,
  below,
}: {
  /** The rows in scope. */
  cards: MissionSessionCard[];
  total: number;
  /** Sessions the server has not sent yet. */
  more: number;
  onMore: () => void;
  scope: Scope;
  onScope: (s: Scope) => void;
  density: Density;
  onDensity: (d: Density) => void;
  selected: ReadonlySet<string>;
  onSelected: (ids: Set<string>) => void;
  cursor: string | null;
  onCursor: (id: string) => void;
  unread: ReadonlySet<string>;
  projectName: (c: MissionSessionCard) => string | undefined;
  actions: CardActions;
  busy: boolean;
  onArchive: () => void;
  onDelete: () => void;
  /** Two-line rows (tablets and phones). */
  stacked: boolean;
  phone: boolean;
  /** Changes with what stands above the list: the list then glides to its new place. */
  below: string;
}) {
  const t = useT();
  const reduced = useReducedMotion();
  const picked = cards.filter((c) => selected.has(c.session_id)).length;
  const casual = cards.filter(isCasual);
  const allOn = cards.length > 0 && picked === cards.length;
  const selectAll = (on: boolean) => onSelected(new Set(on ? cards.map((c) => c.session_id) : []));
  const select = (id: string, on: boolean) => {
    const next = new Set(selected);
    if (on) next.add(id);
    else next.delete(id);
    onSelected(next);
  };
  const scopes = { all: "mc.scope.all", work: stacked ? "mc.scope.workShort" : "mc.scope.work", casual: stacked ? "mc.scope.casualShort" : "mc.scope.casual" } as const;

  return (
    <motion.section
      layout="position"
      layoutDependency={below}
      transition={layoutTransition(reduced)}
      className={`mc-standby is-${stacked ? "standard" : density}`}
      aria-label={t("mc.zone.standby")}
    >
      <div className="mc-standby-head">
        <div className="mc-standby-title">
          <span className="mc-dot lg ok" />
          <h2>{t("mc.zone.standby")}</h2>
          <Count n={total} className="mc-pill neutral mono" />
        </div>
        <div className="mc-standby-tools">
          <SegmentedControl<Scope>
            value={scope}
            onChange={onScope}
            size="sm"
            ariaLabel={t("mc.scope.label")}
            options={(["all", "work", "casual"] as const).map((s) => ({ value: s, label: t(scopes[s]) }))}
          />
          {!stacked && (
            <SegmentedControl<Density>
              value={density}
              onChange={onDensity}
              size="sm"
              ariaLabel={t("mc.density.label")}
              options={[
                { value: "standard", label: t("mc.density.standard") },
                { value: "compact", label: t("mc.density.compact") },
              ]}
            />
          )}
        </div>
      </div>

      <AnimatePresence initial={false}>
        {picked > 0 && (
          <motion.div key="bulk" className="mc-bulk-wrap" variants={reduced ? instantCollapse : collapse} initial="closed" animate="open" exit="closed">
            <div className="mc-bulk" role="toolbar" aria-label={t("mc.bulk.label")}>
              <strong>{t("mc.bulk.selected", { count: picked })}</strong>
              <span className="mc-bulk-actions">
                <button type="button" className="mc-btn outline sm" disabled={busy} onClick={onArchive}>
                  <ArchiveIcon size={14} />
                  {t("mc.bulk.archive")}
                </button>
                <button type="button" className="mc-btn outline danger sm" disabled={busy} onClick={onDelete}>
                  <TrashIcon size={14} />
                  {t("mc.bulk.delete")}
                </button>
                <button type="button" className="mc-btn tertiary sm" onClick={() => onSelected(new Set())}>
                  {t("mc.bulk.clear")}
                </button>
              </span>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      <div role="table" aria-label={t("mc.zone.standby")}>
        <AnimatePresence initial={false}>
          {!stacked && cards.length > 0 && (
            <Fold key="head">
              <div className="mc-srow head" role="row">
                <span role="columnheader" className="mc-srow-check">
                  <Checkbox checked={allOn} onChange={selectAll} ariaLabel={t("mc.list.selectAll")} />
                </span>
                <span role="columnheader">{t("mc.list.session")}</span>
                <span role="columnheader">{t("mc.list.place")}</span>
                <span role="columnheader">{t("mc.list.runtime")}</span>
                <span role="columnheader" className="num">{t("mc.list.age")}</span>
                <span role="columnheader" className="num">{t("mc.list.cost")}</span>
                <span role="columnheader" className="num">{t("mc.list.action")}</span>
              </div>
            </Fold>
          )}
          {cards.map((c) => (
            <Fold key={c.session_id}>
              <Row
                c={c}
                projectName={projectName(c)}
                unread={unread.has(c.session_id)}
                current={cursor === c.session_id}
                selected={selected.has(c.session_id)}
                onSelect={select}
                onCursor={onCursor}
                actions={actions}
                stacked={stacked}
                phone={phone}
              />
            </Fold>
          ))}
          {cards.length === 0 && (
            <Fold key="empty">
              <p className="mc-muted mc-standby-empty">{t("mc.list.empty")}</p>
            </Fold>
          )}
        </AnimatePresence>
      </div>

      <div className="mc-standby-foot">
        <span className="mc-standby-foot-side">
          <span>{t("mc.list.showing", { shown: cards.length, total })}</span>
          {casual.length > 0 && (
            <button type="button" className="mc-link underline" onClick={() => onSelected(new Set(casual.map((c) => c.session_id)))}>
              {t("mc.list.selectCasual")}
            </button>
          )}
        </span>
        <span className="mc-standby-foot-side">
          {!stacked && <span className="mc-keys mono">{t("mc.list.keys")}</span>}
          {more > 0 && (
            <button type="button" className="mc-link" onClick={onMore}>
              {t("mc.list.more", { count: more })}
            </button>
          )}
        </span>
      </div>
    </motion.section>
  );
}
