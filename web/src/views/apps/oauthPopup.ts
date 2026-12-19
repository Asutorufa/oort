import { oauth } from "../../api";

/**
 * Runs an MCP server's OAuth sign-in in a popup and settles when the callback page reports back
 * (it posts `{ type: "oort-oauth", server_id, ok, error }` to its opener) or the popup closes.
 * The popup is opened synchronously so the browser does not block it.
 */
export function authorizeInPopup(serverId: string): Promise<void> {
  const popup = window.open("about:blank", "oort-oauth", "width=520,height=720");
  return new Promise((resolve, reject) => {
    let timer = 0;
    const done = (err?: Error) => {
      window.removeEventListener("message", onMsg);
      window.clearInterval(timer);
      if (err) reject(err);
      else resolve();
    };
    const onMsg = (e: MessageEvent) => {
      const d = e.data as { type?: string; server_id?: string; ok?: boolean; error?: string };
      if (d?.type !== "oort-oauth" || d.server_id !== serverId) return;
      done(d.ok ? undefined : new Error(d.error ?? "authorization failed"));
    };
    window.addEventListener("message", onMsg);
    // Closing the popup ends the wait; the caller re-reads the server's status either way.
    timer = window.setInterval(() => popup?.closed && done(), 800);
    oauth
      .start(serverId)
      .then(({ authorization_url }) => {
        if (popup) popup.location.href = authorization_url;
        else window.location.href = authorization_url;
      })
      .catch((e: unknown) => {
        popup?.close();
        done(e instanceof Error ? e : new Error(String(e)));
      });
  });
}
