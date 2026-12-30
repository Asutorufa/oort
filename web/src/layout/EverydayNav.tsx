import { motion } from "motion/react";
import { AppsIcon, NotebookIcon } from "../brand/AppIcons";
import { BotIcon, ChatBubbleIcon, ClockIcon, LayersIcon } from "../brand/Icons";
import { href, type View } from "../hooks/useHashRoute";
import { useT, type Key } from "../i18n";
import { glide } from "../lib/motion";

/** The Everyday sidebar's destinations (#255): conversations, bots, memories, routines, apps. */
const ITEMS: { view: View; label: Key; icon: typeof AppsIcon }[] = [
  { view: "chat", label: "everyday.nav.chats", icon: ChatBubbleIcon },
  { view: "bots", label: "everyday.nav.bots", icon: BotIcon },
  { view: "library", label: "lib.nav", icon: LayersIcon },
  { view: "memories", label: "everyday.nav.memory", icon: NotebookIcon },
  { view: "schedules", label: "everyday.nav.routines", icon: ClockIcon },
  { view: "apps", label: "everyday.nav.apps", icon: AppsIcon },
];

/**
 * Expanded sidebar: a labelled list in place of Mission Control. No "Conversations" entry: the
 * conversation list sits right below it.
 */
export function EverydayNav({ active, onNavigate }: { active: View; onNavigate?: () => void }) {
  const t = useT();
  return (
    <nav className="ev-nav" aria-label={t("everyday.nav.label")}>
      {ITEMS.filter((i) => i.view !== "chat").map(({ view, label, icon: Icon }) => {
        const on = view === active;
        return (
          <a
            key={view}
            className={`ev-nav-item ${on ? "active" : ""}`}
            href={href(view)}
            aria-current={on ? "page" : undefined}
            onClick={onNavigate}
          >
            {/* One shared highlight glides to the active entry (reduced motion: motion jumps it). */}
            {on && <motion.span layoutId="ev-nav-active" layoutDependency={null} className="ev-nav-active" transition={glide} aria-hidden="true" />}
            <Icon size={15} />
            <span>{t(label)}</span>
          </a>
        );
      })}
    </nav>
  );
}

/** Collapsed 56px rail: the same destinations as icons. */
export function EverydayRail({ active, selected }: { active: View; selected: string | null }) {
  const t = useT();
  return (
    <>
      {ITEMS.map(({ view, label, icon: Icon }) => (
        <a
          key={view}
          className={`sb-icon ${view === active ? "active" : ""}`}
          href={href(view, view === "chat" ? selected : null)}
          title={t(label)}
          aria-label={t(label)}
          aria-current={view === active ? "page" : undefined}
        >
          <Icon size={16} />
        </a>
      ))}
    </>
  );
}
