/** What a `save_sticker_pack` / `save_sticker` approval card shows (#45). */
import type { ApprovalPreview, StickerMeta } from "../../api/types";
import { useT } from "../../i18n";
import { StickerView } from "./Sticker";

type PackP = Extract<ApprovalPreview, { kind: "sticker_pack" }>;
type StickerP = Extract<ApprovalPreview, { kind: "sticker" }>;

const onOff = (v: boolean | null, on: string, off: string) => (v == null ? null : v ? on : off);

export function StickerPackPreview({ p }: { p: PackP }) {
  const t = useT();
  return (
    <div className="kv-preview sticker-approval">
      <div>
        <span className="muted">{t("stickers.approval.pack")}</span> <b className="mono">{p.pack}</b>
        {p.name && <span> · {p.name}</span>}
        {p.delete ? (
          <span className="pill warn">{t("stickers.approval.deletePack")}</span>
        ) : (
          !p.exists && <span className="pill">{t("stickers.approval.newPack")}</span>
        )}
        {p.sticker_count != null && <span className="muted"> · {t("stickers.count", { count: p.sticker_count })}</span>}
      </div>
      {p.files.length > 0 && (
        <div>
          <span className="muted">{t("stickers.approval.add")}</span>
          <ul className="sticker-approval-list">
            {p.files.map((f) => (
              <li key={f.path}>
                <code>{f.path}</code> → <b className="mono">{f.id}</b>
                {f.replaces && <span className="pill warn">{t("approval.overwrite")}</span>}
                {(f.emoji || f.label) && <span> {[f.emoji, f.label].filter(Boolean).join(" ")}</span>}
              </li>
            ))}
          </ul>
        </div>
      )}
      {p.telegram && (
        <div>
          <span className="muted">{t("stickers.approval.telegram")}</span> <code>t.me/addstickers/{p.telegram}</code>
        </div>
      )}
      {p.remove.length > 0 && (
        <div>
          <span className="muted">{t("stickers.approval.remove")}</span> <code>{p.remove.join(", ")}</code>
        </div>
      )}
      {(p.enabled != null || p.ai_enabled != null) && (
        <div>
          {[
            p.enabled != null && `${t("stickers.enable")}: ${onOff(p.enabled, "on", "off")}`,
            p.ai_enabled != null && `${t("stickers.allowAi")}: ${onOff(p.ai_enabled, "on", "off")}`,
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
      )}
      <div className="note">{t("stickers.approval.note")}</div>
    </div>
  );
}

const FIELDS: (keyof StickerMeta)[] = ["emoji", "label", "text", "mood", "when"];
const show = (v: StickerMeta[keyof StickerMeta] | undefined) => (Array.isArray(v) ? v.join(", ") : (v ?? ""));

export function StickerPreview({ p }: { p: StickerP }) {
  const t = useT();
  const changed = FIELDS.filter((k) => show(p.before?.[k]) !== show(p.after[k]));
  return (
    <div className="kv-preview sticker-approval">
      <div className="sticker-approval-head">
        {p.exists && !p.path && <StickerView pack={p.pack} id={p.id} size={72} />}
        <div>
          <b className="mono">
            {p.pack}/{p.id}
          </b>
          {p.delete ? (
            <span className="pill warn">{t("stickers.approval.deleteSticker")}</span>
          ) : p.path ? (
            <span className="pill">{p.exists ? t("stickers.approval.newImage") : t("stickers.approval.newSticker")}</span>
          ) : null}
          {p.path && (
            <div>
              <code>{p.path}</code>
            </div>
          )}
          {p.starred != null && <div>{p.starred ? t("stickers.starred") : t("stickers.unstar")}</div>}
        </div>
      </div>
      {!p.delete && changed.length > 0 && (
        <table className="sticker-approval-diff">
          <tbody>
            {changed.map((k) => (
              <tr key={k}>
                <th>{t(`stickers.field.${k}`)}</th>
                <td className="before">{show(p.before?.[k]) || "—"}</td>
                <td className="after">{show(p.after[k]) || "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
