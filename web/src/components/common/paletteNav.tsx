import type { Preset } from "../../api/types";
import { AppsIcon } from "../../brand/AppIcons";
import { BotIcon, EyeOffIcon, LayersIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import type { T } from "../../i18n";
import { botName, sortBots } from "../../lib/bots";
import { switchUiMode } from "../../lib/uiMode";
import type { UiMode } from "../../lib/uiModeModel";
import { chatWith } from "../../views/bots/chatWith";
import { BotAvatar } from "../everyday/BotAvatar";
import type { PaletteItem } from "./commandPaletteUtils";

/**
 * The palette's places and bots (#255, #256): the mode switch, Mission Control, My Bots and
 * Connect My Apps, then one "Chat with …" per Named Bot, which starts a new chat with it.
 */
export function navItems({ t, uiMode, presets, onClose }: { t: T; uiMode: UiMode; presets: readonly Preset[]; onClose: () => void }): PaletteItem[] {
  const go = (run: () => void) => () => {
    onClose();
    run();
  };
  const actions = t("cmdk.section.actions");
  return [
    {
      id: "action:private-chat",
      section: actions,
      label: t("private.new"),
      icon: <EyeOffIcon size={15} />,
      keywords: "private incognito temporary ephemeral chat new",
      onSelect: go(() => navigate("private")),
    },
    {
      id: "action:ui-mode",
      section: actions,
      label: t(uiMode === "everyday" ? "everyday.switchToWorkbench" : "everyday.switchToEveryday"),
      icon: <LayersIcon size={15} />,
      keywords: "everyday workbench mode simple developer view interface",
      onSelect: go(() => switchUiMode(uiMode === "everyday" ? "workbench" : "everyday")),
    },
    {
      id: "action:mission-control",
      section: actions,
      label: t("mc.nav"),
      icon: <LayersIcon size={15} />,
      keywords: "mission control board dashboard sessions agents approve",
      onSelect: go(() => navigate("mission")),
    },
    {
      id: "nav:library",
      section: actions,
      label: t("lib.nav"),
      icon: <LayersIcon size={15} />,
      keywords: "library notes artifacts canvas documents notebooks sections",
      onSelect: go(() => navigate("library")),
    },
    {
      id: "nav:bots",
      section: actions,
      label: t("everyday.nav.bots"),
      icon: <BotIcon size={15} />,
      keywords: "my bots named assistants roster personas",
      onSelect: go(() => navigate("bots")),
    },
    {
      id: "nav:apps",
      section: actions,
      label: t("everyday.nav.apps"),
      icon: <AppsIcon size={15} />,
      keywords: "connect apps connectors gmail calendar notion telegram mcp",
      onSelect: go(() => navigate("apps")),
    },
    ...sortBots(presets).map(
      (bot): PaletteItem => ({
        id: `bot:${bot.id}`,
        section: t("bots.palette.section"),
        label: t("bots.palette.chat", { name: botName(bot) }),
        sublabel: bot.bio || undefined,
        icon: <BotAvatar bot={bot} size={18} />,
        keywords: `bot chat ${bot.name} ${bot.bio ?? ""}`,
        onSelect: go(() => chatWith(bot)),
      }),
    ),
  ];
}
