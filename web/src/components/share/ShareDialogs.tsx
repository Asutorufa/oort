import { useT } from "../../i18n";
import { Modal } from "../common";
import { BundleShare } from "./BundleShare";
import { ConversationShare } from "./ConversationShare";
import type { ShareTarget } from "./events";
import { ImportDialog } from "./ImportDialog";
import { LinkMaker } from "./LinkMaker";

export default function ShareDialogs({ target, onClose }: { target: ShareTarget; onClose: () => void }) {
  const t = useT();
  switch (target.type) {
    case "conversation":
      return <ConversationShare sessionId={target.sessionId} title={target.title} onClose={onClose} />;
    case "bundle":
      return <BundleShare kind={target.kind} id={target.id} name={target.name} onClose={onClose} />;
    case "import":
      return <ImportDialog file={target.file} onClose={onClose} />;
    case "link":
      return (
        <Modal title={t("share.link")} subtitle={target.title} onClose={onClose}>
          <LinkMaker source={() => target.source} />
        </Modal>
      );
  }
}
