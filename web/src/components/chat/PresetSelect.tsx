import type { Preset } from "../../api/types";
import { LayersIcon } from "../../brand/Icons";
import { useT, type T } from "../../i18n";
import { botName, sortBots } from "../../lib/bots";
import { BotAvatar } from "../everyday/BotAvatar";
import { PickList, type PickItem } from "../ui";
import { SettingsLink, SettingsSection, type SettingsPage } from "./ComposerSettings";

/** A bot's own picture, or the sign of a plain preset. */
export function PresetIcon({ preset, size }: { preset: Preset; size: number }) {
  return preset.is_bot ? <BotAvatar bot={preset} size={size} /> : <LayersIcon size={size - 2} />;
}

interface PresetChoice {
  presets: Preset[];
  value: string | null;
  /** Name of the selected project's default preset, which applies while none is picked. */
  projectDefault?: string | null;
}

/** The preset of a new chat, in the composer's settings; `presetPage` has the others. */
export function PresetSetting({ presets, value, projectDefault }: PresetChoice) {
  const t = useT();
  const picked = presets.find((p) => p.id === value);
  return (
    <SettingsSection title={t("presets.label")}>
      <SettingsLink
        page="preset"
        icon={picked ? <PresetIcon preset={picked} size={20} /> : <LayersIcon size={16} />}
        label={picked ? botName(picked) : projectDefault || t("presets.none")}
        description={t(picked ? "presets.fixesTools" : projectDefault ? "presets.projectDefaultHint" : "presets.noneHint")}
      />
    </SettingsSection>
  );
}

/** Every preset, bots first, with a search. */
export function presetPage(t: T, { presets, value, projectDefault }: PresetChoice, onChange: (id: string | null) => void): SettingsPage {
  const bots = sortBots(presets);
  const plain = presets.filter((p) => !p.is_bot);
  const item = (p: Preset): PickItem => ({
    value: p.id,
    label: botName(p),
    description: p.bio || p.description || undefined,
    tag: p.bio || p.description ? undefined : p.model || undefined,
    icon: <PresetIcon preset={p} size={20} />,
    group: t(p.is_bot ? "bots.title" : "presets.title"),
  });
  return {
    id: "preset",
    title: t("presets.label"),
    content: (done) => (
      <PickList
        label={t("presets.label")}
        placeholder={t("presets.search")}
        value={value ?? ""}
        onPick={(id) => {
          onChange(id || null);
          done();
        }}
        items={[{ value: "", label: projectDefault || t("presets.none"), description: t(projectDefault ? "presets.projectDefaultHint" : "presets.noneHint") }, ...bots.map(item), ...plain.map(item)]}
      />
    ),
  };
}
