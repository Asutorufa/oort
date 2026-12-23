import { motion, useReducedMotion } from "motion/react";
import { useState, type ReactNode, type RefObject } from "react";
import type { AccountQuota, CardProtocol } from "../../api/missionControl";
import { MenuIcon, PlusIcon, SearchIcon } from "../../brand/Icons";
import { AcpQuotaPill } from "../../components/chat/AcpQuotaPill";
import type { BoardConnection } from "../../hooks/useMissionBoard";
import { useT } from "../../i18n";
import { formatCost, type BoardFilter, type ProtocolFilter } from "../../lib/missionBoard";
import { spring } from "../../lib/motion";
import { COMMAND_PALETTE_SHORTCUT } from "../../lib/shortcuts";
import { Count } from "./motion";

const PROTOCOLS: CardProtocol[] = ["native", "codex_app_server", "acp"];

/** The command bar: title, filter, quota, batch approval and dispatch, then the filter row. */
export function MissionHeader({
  tier,
  connection,
  quotas,
  kpis,
  filter,
  onFilter,
  projects,
  searchRef,
  batch,
  onDispatch,
  onOpenMenu,
}: {
  tier: "phone" | "tablet" | "desktop";
  connection: BoardConnection;
  quotas: AccountQuota[];
  kpis: { worktree_files: number; spend_usd: number } | null;
  filter: BoardFilter;
  onFilter: (f: BoardFilter) => void;
  projects: { id: string; name: string }[];
  searchRef: RefObject<HTMLInputElement | null>;
  batch: ReactNode;
  onDispatch: () => void;
  onOpenMenu?: () => void;
}) {
  const t = useT();
  const reduced = useReducedMotion();
  const slide = reduced ? { duration: 0 } : spring;
  const [searching, setSearching] = useState(false);
  const { project, protocol, query } = filter;
  const phone = tier === "phone";
  const live = connection === "live";
  const spend = formatCost(kpis?.spend_usd) ?? "$0.00";

  const title = (
    <>
      <h1 className="mc-title">{t("mc.title")}</h1>
      <span className={`mc-live mono ${live ? "on" : "off"}`} role="status">
        <span className={`mc-dot ${live ? "ok" : "warn"}`} />
        {live ? t(tier === "desktop" ? "mc.live" : "mc.liveShort") : t("mc.reconnecting")}
      </span>
    </>
  );
  const search = (
    <label className="mc-search">
      <SearchIcon size={15} />
      <input
        ref={searchRef}
        value={query}
        placeholder={t("mc.searchPlaceholder")}
        aria-label={t("mc.searchPlaceholder")}
        onChange={(e) => onFilter({ ...filter, query: e.target.value })}
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.nativeEvent.isComposing) {
            if (query) onFilter({ ...filter, query: "" });
            else e.currentTarget.blur();
          }
        }}
      />
      {!phone && <kbd className="mc-kbd mono">{COMMAND_PALETTE_SHORTCUT}</kbd>}
    </label>
  );
  const quota = quotas.map((q) => (
    <span key={q.agent_id} className="mc-quota">
      <AcpQuotaPill limits={q.limits} account={q.agent_name} />
    </span>
  ));
  const numbers = kpis && (
    <div className="mc-kpis mono">
      {tier === "desktop" ? (
        <>
          <span>
            <Count n={kpis.worktree_files} className="mc-kpi-value" /> {t("mc.kpi.worktreeFiles")}
          </span>
          <span aria-hidden="true">·</span>
          <span>
            <Count n={spend} className="mc-kpi-value" /> {t("mc.kpi.spend")}
          </span>
        </>
      ) : (
        <span title={`${t("mc.kpi.worktreeFiles")} · ${t("mc.kpi.spend")}`}>{t("mc.kpi.short", { files: kpis.worktree_files, spend })}</span>
      )}
    </div>
  );
  const chip = (key: string, label: string, on: boolean, onClick: () => void, layoutId?: string) => (
    <button key={key} type="button" className={`mc-chip ${on ? "on" : ""}`} aria-pressed={on} onClick={onClick}>
      {on && <motion.span layoutId={layoutId} className="mc-chip-pill" transition={slide} />}
      <span className="mc-chip-label">{label}</span>
    </button>
  );
  const projectChips = projects.map((p) =>
    chip(p.id, p.name, project === p.id, () => onFilter({ ...filter, project: phone && project === p.id ? null : p.id }), "mc-chip-on"),
  );

  if (phone) {
    return (
      <header className="mc-head is-phone">
        <div className="mc-row mc-bar">
          <div className="mc-row-left">
            {onOpenMenu && (
              <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")} title={t("sidebar.openMenu")}>
                <MenuIcon size={17} />
              </button>
            )}
            {title}
          </div>
          <div className="mc-row-right">
            <button
              type="button"
              className="mc-round"
              aria-label={t("mc.searchPlaceholder")}
              aria-expanded={searching || query !== ""}
              onClick={() => {
                if (searching && query) onFilter({ ...filter, query: "" });
                setSearching(!searching);
              }}
            >
              <SearchIcon size={16} />
            </button>
            <button type="button" className="mc-round primary" aria-label={t("mc.dispatch")} title={t("mc.dispatch")} onClick={onDispatch}>
              <PlusIcon size={18} />
            </button>
          </div>
        </div>
        {(searching || query !== "") && search}
        {(quotas.length > 0 || kpis) && (
          <div className="mc-row">
            <div className="mc-row-left">{quota}</div>
            {numbers}
          </div>
        )}
        <div className="mc-strip">
          {chip("all", t("mc.protocol.all"), project == null && protocol === "all", () => onFilter({ ...filter, project: null, protocol: "all" }))}
          {projectChips}
          {PROTOCOLS.map((p) => chip(p, t(`mc.protocol.${p}`), protocol === p, () => onFilter({ ...filter, protocol: protocol === p ? "all" : p })))}
        </div>
      </header>
    );
  }

  const filters = (
    <div className="mc-strip">
      {chip("all", t("mc.allProjects"), project == null, () => onFilter({ ...filter, project: null }), "mc-chip-on")}
      {projectChips}
      <span className="mc-divider" aria-hidden="true" />
      <div className="mc-tabs" role="radiogroup" aria-label={t("mc.dispatch.backend")}>
        {(["all", ...PROTOCOLS] as ProtocolFilter[]).map((p) => (
          <button key={p} type="button" role="radio" aria-checked={protocol === p} className={`mc-tab ${protocol === p ? "on" : ""}`} onClick={() => onFilter({ ...filter, protocol: p })}>
            {protocol === p && <motion.span layoutId="mc-tab-on" className="mc-tab-pill" transition={slide} />}
            <span className="mc-chip-label">{t(`mc.protocol.${p}`)}</span>
          </button>
        ))}
      </div>
    </div>
  );
  return (
    <header className="mc-head">
      <div className="mc-row">
        <div className="mc-row-left grow">
          {title}
          {tier === "desktop" && search}
        </div>
        <div className="mc-row-right">
          {quota}
          {batch}
          <button type="button" className="mc-btn primary" onClick={onDispatch}>
            <PlusIcon size={16} />
            {t(tier === "desktop" ? "mc.dispatch" : "mc.dispatchShort")}
          </button>
        </div>
      </div>
      {tier === "tablet" ? (
        <>
          <div className="mc-row">
            {search}
            {numbers}
          </div>
          {filters}
        </>
      ) : (
        <div className="mc-row mc-row-2">
          {filters}
          {numbers}
        </div>
      )}
    </header>
  );
}
