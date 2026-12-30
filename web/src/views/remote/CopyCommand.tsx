import { useState } from "react";
import { CheckIcon, CopyIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

/** A shell command with a copy button. */
export function CopyCommand({ command }: { command: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <div className="ssh-cmd">
      <code className="mono">{command}</code>
      <button
        type="button"
        className="btn small"
        onClick={() =>
          void navigator.clipboard?.writeText(command).then(() => {
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1500);
          })
        }
      >
        {copied ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
        {t(copied ? "ssh.copied" : "ssh.copy")}
      </button>
    </div>
  );
}
