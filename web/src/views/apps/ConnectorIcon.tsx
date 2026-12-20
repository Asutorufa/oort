import { CalendarIcon, MailIcon, PageIcon, RssIcon } from "../../brand/AppIcons";
import { FolderOpenIcon, GlobeIcon, SendIcon } from "../../brand/Icons";
import type { ConnectorId } from "../../lib/connectors";

const ICONS: Record<ConnectorId, typeof MailIcon> = {
  gmail: MailIcon,
  google_calendar: CalendarIcon,
  telegram: SendIcon,
  notion: PageIcon,
  web_reader: RssIcon,
  documents: FolderOpenIcon,
  browser: GlobeIcon,
};

export function ConnectorIcon({ id, size = 18 }: { id: ConnectorId; size?: number }) {
  const Icon = ICONS[id];
  return <Icon size={size} />;
}
