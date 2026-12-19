import type { Preset } from "../../api/types";
import { useT } from "../../i18n";
import { botName } from "../../lib/bots";
import { Select } from "../ui";
import { BotAvatar } from "./BotAvatar";

/** The composer's "Maya ▾" picker (#255): which bot a new conversation talks to. */
export function BotSelect({ bots, value, onChange }: { bots: Preset[]; value: string | null; onChange: (id: string | null) => void }) {
  const t = useT();
  if (bots.length === 0) return null;
  const current = bots.find((b) => b.id === value);
  return (
    <Select<string>
      variant="tool"
      placement="top"
      align="end"
      className="ev-bot-pick"
      ariaLabel={t("bots.pick")}
      title={t("bots.pick")}
      icon={current ? <BotAvatar bot={current} size={18} /> : undefined}
      value={value ?? ""}
      onChange={(v) => onChange(v || null)}
      renderValue={() => (current ? botName(current) : t("bots.noBot"))}
      options={[
        ...bots.map((b) => ({ value: b.id, label: botName(b), description: b.bio || undefined, icon: <BotAvatar bot={b} size={18} /> })),
        { value: "", label: t("bots.noBot"), description: t("bots.noBotHint") },
      ]}
    />
  );
}
