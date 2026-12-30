/** What to run on another machine to install and connect `oort-node` (#322). */

export type NodeOs = "linux" | "macos" | "windows";
export const NODE_OSES: NodeOs[] = ["linux", "macos", "windows"];

/** The rolling release that every push to main refreshes. */
const DOWNLOADS = "https://github.com/Asutorufa/oort/releases/download/main";

const UNIX_DIR = "~/.local/bin";
const WINDOWS_DIR = "$env:LOCALAPPDATA\\oort-node";

export function installCommand(os: NodeOs): string {
  if (os === "windows") {
    return `$zip = "$env:TEMP\\oort-node.zip"; Invoke-WebRequest ${DOWNLOADS}/oort-node-windows-x86_64.zip -OutFile $zip; Expand-Archive $zip "${WINDOWS_DIR}" -Force`;
  }
  const file = os === "macos" ? "oort-node-macos-$(uname -m)" : "oort-node-linux-$(uname -m)-musl";
  return `mkdir -p ${UNIX_DIR} && curl -fsSL "${DOWNLOADS}/${file}.tar.gz" | tar -xz -C ${UNIX_DIR} oort-node`;
}

/**
 * `command` (`oort-node connect …`, from the server) with the path it was installed to; as a
 * `service`, it goes on in the background and starts again with the machine.
 */
export function connectCommand(os: NodeOs, command: string, service: boolean): string {
  const args = command.replace(/^oort-node\s+/, "").replace(/^connect\b/, service ? "service install" : "connect");
  return os === "windows" ? `& "${WINDOWS_DIR}\\oort-node.exe" ${args}` : `${UNIX_DIR}/oort-node ${args}`;
}

export type AddressIssue = "loopback" | "insecure";

/** Why the address in the command may not do: only this machine reaches it, or it is not HTTPS. */
export function addressIssue(serverUrl: string): AddressIssue | null {
  const url = URL.parse(serverUrl);
  if (!url) return null;
  if (/^(localhost|127(\.\d+){3}|\[::1\])$/.test(url.hostname)) return "loopback";
  return url.protocol === "https:" ? null : "insecure";
}

export function guessOs(platform: string): NodeOs {
  return /mac|iphone|ipad/i.test(platform) ? "macos" : /win/i.test(platform) ? "windows" : "linux";
}
