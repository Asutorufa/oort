import { AppsIcon, NotebookIcon, SwapIcon } from "../brand/AppIcons";
import { BotIcon, ChatBubbleIcon, ClockIcon } from "../brand/Icons";
import { href, type View } from "../hooks/useHashRoute";
import { useT, type Key } from "../i18n";
import { setUiMode, useUiMode } from "../lib/uiMode";

/** The Everyday sidebar's destinations (#255): conversations, bots, memories, routines, apps. */
const ITEMS: { view: View; label: Key; icon: typeof AppsIcon }[] = [
  { view: "chat", label: "everyday.nav.chats", icon: ChatBubbleIcon },
  { view: "bots", label: "everyday.nav.bots", icon: BotIcon },
  { view: "memories", label: "everyday.nav.memory", icon: NotebookIcon },
  { view: "schedules", label: "everyday.nav.routines", icon: ClockIcon },
  { view: "apps", label: "everyday.nav.apps", icon: AppsIcon },
];

/** Expanded sidebar: a labelled list in place of Mission Control. */
export function EverydayNav({ active, selected, onNavigate }: { active: View; selected: string | null; onNavigate?: () => void }) {
  const t = useT();
  return (
    <nav className="ev-nav" aria-label={t("everyday.nav.label")}>
      {ITEMS.map(({ view, label, icon: Icon }) => {
        const on = view === active;
        return (
          <a
            key={view}
            className={`ev-nav-item ${on ? "active" : ""}`}
            href={href(view, view === "chat" ? selected : null)}
            aria-current={on ? "page" : undefined}
            onClick={onNavigate}
          >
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

/** Sidebar footer action: switch to the other mode (Everyday ⇄ Workbench). */
export function SwitchUiMode() {
  const t = useT();
  // The saved mode, not `useSimplified`: Everyday + Advanced shows the Workbench sidebar but is
  // still Everyday.
  const everyday = useUiMode().mode === "everyday";
  return (
    <button type="button" className="sb-settings ev-switch" onClick={() => setUiMode(everyday ? "workbench" : "everyday")}>
      <SwapIcon size={16} />
      <span className="sb-settings-label">{t(everyday ? "everyday.switchToWorkbench" : "everyday.switchToEveryday")}</span>
    </button>
  );
}
