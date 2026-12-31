/** Something a bot wrote to a chat by itself (#293): stored with the user role, shown as its own words. */
import type { RawMessage, SessionBot } from "../../api/types";
import type { Mood } from "../../lib/botStage";
import { useT } from "../../i18n";
import { StickerView } from "../stickers/Sticker";
import { hasMarker, segments } from "../stickers/markers";
import { Markdown } from "./LazyMarkdown";
import { MessageActions } from "./MessageActions";
import { Turn } from "./ThreadUserBubble";

export function OutreachTurn({ msg, bot, highlighted, mood, onQuote }: { msg: RawMessage; bot?: SessionBot; mood?: Mood; highlighted?: boolean; onQuote?: (text: string) => void }) {
  const t = useT();
  const text = msg.tag?.text ?? "";
  const parts = hasMarker(text) ? segments(text) : [{ kind: "text" as const, text }];
  return (
    <Turn seq={msg.seq} highlighted={highlighted} bot={bot} mood={mood}>
      <span className="outreach-label" title={t("outreach.hint")}>
        {t("outreach.label")}
      </span>
      {parts.map((p, i) =>
        p.kind === "sticker" ? (
          <StickerView key={i} pack={p.pack} id={p.id} className="sticker-assistant" />
        ) : (
          <div key={i} data-quote-content="">
            <Markdown text={p.text} />
          </div>
        ),
      )}
      <div className="msg-actions">
        <MessageActions text={text} onQuote={onQuote} />
      </div>
    </Turn>
  );
}
