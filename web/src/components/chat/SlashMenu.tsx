import { useEffect, useRef } from "react";
import type { CommandInfo } from "../../api/types";
import { useT, type Key, type T } from "../../i18n";

/** Japanese descriptions for the builtin commands (the server's text is English). */
const COMMAND_TEXT: Record<string, Key> = {
  compact: "cmd.desc.compact",
  approval: "cmd.desc.approval",
  stop: "cmd.desc.stop",
  export: "cmd.desc.export",
  new: "cmd.desc.new",
};
// An agent's command of the same name (an ACP agent's own `/compact`) keeps its own text.
const describe = (t: T, c: CommandInfo) => (c.kind === "command" && !c.agent && COMMAND_TEXT[c.name] ? t(COMMAND_TEXT[c.name]) : c.description);

export interface SlashGroups {
  skills: CommandInfo[];
  agent: CommandInfo[];
  system: CommandInfo[];
  mcpPrompts: CommandInfo[];
}

/** The composer's `/` palette. The textarea keeps the focus and the keyboard. */
export function SlashMenu({ groups, flat, selected, onSelect, onChoose }: {
  groups: SlashGroups;
  /** Every row in the order shown, which `selected` counts through. */
  flat: CommandInfo[];
  selected: number;
  onSelect: (index: number) => void;
  onChoose: (c: CommandInfo) => void;
}) {
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  // Keyboard selection keeps the chosen row in view.
  useEffect(() => {
    box.current?.querySelector("li.active")?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  const option = (c: CommandInfo) => {
    const i = flat.indexOf(c);
    if (c.kind === "mcp_prompt") {
      return (
        <li
          key={`${c.kind}:${c.name}`}
          className={`slash-row-mcp ${i === selected ? "active" : ""}`}
          onMouseEnter={() => onSelect(i)}
          onMouseDown={(e) => (e.preventDefault(), onChoose(c))}
        >
          <span className="slash-name">/{c.name}</span>
          <span className="slash-desc">
            {c.description}
            {c.argument_hint ? ` (${c.argument_hint})` : ""}
          </span>
          {c.server && <span className="mcp-badge-server">{c.server}</span>}
        </li>
      );
    }
    return (
      <li key={`${c.kind}:${c.name}`} className={i === selected ? "active" : ""} onMouseEnter={() => onSelect(i)} onMouseDown={(e) => (e.preventDefault(), onChoose(c))}>
        <span className="slash-name">/{c.name}</span>
        <span className="slash-hint">{c.argument_hint ?? ""}</span>
        <span className="slash-desc">
          {describe(t, c)}
          {c.subagent && <span className="pill tiny">Subagent</span>}
        </span>
      </li>
    );
  };

  return (
    <div ref={box} className="slash-menu" role="listbox">
      {groups.skills.length > 0 && (
        <>
          <div className="slash-group">{t("composer.skills")}</div>
          <ul>{groups.skills.map(option)}</ul>
        </>
      )}
      {groups.agent.length > 0 && (
        <>
          <div className={`slash-group ${groups.skills.length > 0 ? "slash-group-sep" : ""}`}>{t("acp.commands")}</div>
          <ul>{groups.agent.map(option)}</ul>
        </>
      )}
      {groups.system.length > 0 && (
        <>
          <div className={`slash-group ${groups.skills.length > 0 || groups.agent.length > 0 ? "slash-group-sep" : ""}`}>{t("composer.commands")}</div>
          <ul>{groups.system.map(option)}</ul>
        </>
      )}
      {groups.mcpPrompts.length > 0 && (
        <>
          <div className={`slash-group ${(groups.skills.length > 0 || groups.agent.length > 0 || groups.system.length > 0) ? "slash-group-sep" : ""}`}>{t("composer.mcpPrompts")}</div>
          <ul>{groups.mcpPrompts.map(option)}</ul>
        </>
      )}
      <div className="slash-foot">
        <kbd>↑</kbd>
        <kbd>↓</kbd> {t("composer.navigate")} <kbd>Enter</kbd> {t("composer.choose")} <kbd>Esc</kbd> {t("composer.dismiss")}
      </div>
    </div>
  );
}
