/** Pieces of the Memory Notebook (#257): category chips, list rows and the bot visibility card. */
import type { Memory, Preset } from "../../api/types";
import { BotIcon, LockIcon } from "../../brand/Icons";
import { BotAvatar } from "../../components/everyday/BotAvatar";
import { ItemHighlight } from "../../components/settings/MasterDetail";
import { Checkbox, SegmentedControl } from "../../components/ui";
import { useT, type Key } from "../../i18n";
import { botName } from "../../lib/bots";
import { MEMORY_CATEGORIES, type Category } from "../../lib/memories";

export const categoryLabel = (c: Category) => `memnb.cat.${c}` as Key;

/** All + one chip per category, with how many memories each holds. */
export function CategoryChips({ value, counts, onChange }: { value: Category | ""; counts: Map<string, number>; onChange: (c: Category | "") => void }) {
  const t = useT();
  const total = [...counts.values()].reduce((a, b) => a + b, 0);
  const chips: [Category | "", Key, number][] = [["", "memnb.cat.all", total], ...MEMORY_CATEGORIES.map((c): [Category, Key, number] => [c, categoryLabel(c), counts.get(c) ?? 0])];
  return (
    <div className="mem-chips" role="toolbar" aria-label={t("memnb.category")}>
      {chips.map(([c, label, n]) => (
        <button key={c || "all"} type="button" className={`mem-chip ${value === c ? "on" : ""}`} aria-pressed={value === c} onClick={() => onChange(c)}>
          {t(label)}
          <span className="mem-filter-count">{n}</span>
        </button>
      ))}
    </div>
  );
}

export function MemoryRow({ m, selected, onOpen }: { m: Memory; selected: boolean; onOpen: () => void }) {
  const t = useT();
  return (
    <button type="button" className={`mem-item ${selected ? "selected" : ""} ${m.enabled ? "" : "off"}`} aria-current={selected || undefined} onClick={onOpen}>
      {selected && <ItemHighlight />}
      <div className="mem-item-top">
        <span className="mem-item-title">{m.title}</span>
        <span className="mem-item-badges">
          {m.updated_by === "user" && (
            <span className="mem-lock" title={t("memnb.byUser")}>
              <LockIcon size={12} />
            </span>
          )}
          {m.scope_type !== "global" && (
            <span className="mem-scope-badge" title={t("memnb.section.who")}>
              <BotIcon size={11} /> {t("memnb.private")}
            </span>
          )}
          {!m.enabled && <span className="mem-scope-badge">{t("memnb.off")}</span>}
          <span className="mem-scope-badge">{t(categoryLabel(m.category ?? "general"))}</span>
        </span>
      </div>
      <span className="mem-item-sub">{m.content}</span>
    </button>
  );
}

/** Every assistant, or only the bots ticked here. */
export function VisibilityCard({
  bots,
  everyone,
  picked,
  onEveryone,
  onPicked,
}: {
  bots: Preset[];
  everyone: boolean;
  picked: string[];
  onEveryone: (v: boolean) => void;
  onPicked: (ids: string[]) => void;
}) {
  const t = useT();
  const none = !everyone && picked.length === 0;
  return (
    <section className="mem-card">
      <div className="mem-card-head">
        <h3>{t("memnb.section.who")}</h3>
        <p>{t("memnb.section.whoSub")}</p>
      </div>
      {bots.length === 0 ? (
        <p className="muted">{t("memnb.noBots")}</p>
      ) : (
        <>
          <SegmentedControl<"all" | "some">
            size="sm"
            ariaLabel={t("memnb.section.who")}
            value={everyone ? "all" : "some"}
            onChange={(v) => onEveryone(v === "all")}
            options={[
              { value: "all", label: t("memnb.everyone") },
              { value: "some", label: t("memnb.onlyBots") },
            ]}
          />
          {everyone ? (
            <p className="muted">{t("memnb.everyoneHint")}</p>
          ) : (
            <ul className="mem-bot-list">
              {bots.map((b) => {
                const on = picked.includes(b.id);
                const toggle = (v: boolean) => onPicked(v ? [...picked, b.id] : picked.filter((id) => id !== b.id));
                return (
                  <li key={b.id}>
                    <Checkbox checked={on} onChange={toggle} ariaLabel={botName(b)} />
                    <button type="button" className="mem-bot-name" onClick={() => toggle(!on)}>
                      <BotAvatar bot={b} size={22} />
                      <span>{botName(b)}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          {none && <p className="mem-warn">{t("memnb.pickBot")}</p>}
        </>
      )}
    </section>
  );
}
