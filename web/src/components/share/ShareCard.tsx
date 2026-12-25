import type { Ref } from "react";
import type { AgentPayload, PromptPayload, ShareBundle } from "../../api/share";
import { useT, type Key } from "../../i18n";
import { BotAvatar } from "../everyday/BotAvatar";
import { ThemeScope, useTheme } from "../../theme/ThemeProvider";
import { kindKey } from "./BundleShare";

/** The picture of a share file: who it is and what it works with. */
export function ShareCard({ bundle, ref }: { bundle: ShareBundle; ref?: Ref<HTMLDivElement> }) {
  const t = useT();
  const { mode } = useTheme();
  const { meta, kind } = bundle;
  const agent = kind === "prompt_template" ? null : (bundle.payload as AgentPayload);
  const persona = agent?.persona;
  const name = persona?.display_name.trim() || meta.name;
  const about = persona?.bio.trim() || meta.description || (agent ? "" : (bundle.payload as PromptPayload).prompt);
  const uses = agent ? [...agent.builtin_groups.map((g) => t(`groups.${g}` as Key)), ...agent.mcp_servers, ...agent.skills.map((s) => `/${s}`)] : (bundle.payload as PromptPayload).suggested_tools;
  return (
    <ThemeScope mode={mode} className="share-card-scope">
      <div className="share-card" ref={ref}>
        <div className="share-card-kind">{t(kindKey(kind))}</div>
        <div className="share-card-head">
          <BotAvatar bot={{ id: "", name, display_name: name, avatar_kind: persona?.avatar_kind ?? null, avatar_ref: persona?.avatar_ref ?? null }} size={56} />
          <div>
            <b>{kind === "prompt_template" ? `/${name}` : name}</b>
            {meta.author && <span>{t("share.import.by", { author: meta.author })}</span>}
          </div>
        </div>
        {about && <p>{about}</p>}
        <div className="share-card-chips">
          {uses.slice(0, 6).map((u) => (
            <span key={u}>{u}</span>
          ))}
          {uses.length > 6 && <span>+{uses.length - 6}</span>}
          {meta.tags.slice(0, 4).map((x) => (
            <span key={`#${x}`} className="tag">
              #{x}
            </span>
          ))}
        </div>
        <div className="share-card-foot">
          <b>Oort</b>
          <span>{t("share.card.import")}</span>
        </div>
      </div>
    </ThemeScope>
  );
}
