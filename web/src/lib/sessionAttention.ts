/**
 * Which session this tab is looking at (#98): reads it when it comes into view, and tells the
 * server so that it does not notify about what someone is watching. No React or DOM here.
 */

export interface AttentionDeps {
  /** Whether the session has unread notifications, or an unread unattended run. */
  hasUnread: (sessionId: string) => boolean;
  /** `POST /api/sessions/{id}/read`. */
  markRead: (sessionId: string) => Promise<unknown>;
  /** `PUT /api/notifications/focus`. */
  report: (sessionId: string | null, visible: boolean) => void;
}

export class SessionAttention {
  private session: string | null = null;
  private visible: boolean;
  private readonly deps: AttentionDeps;

  constructor(deps: AttentionDeps, visible = true) {
    this.deps = deps;
    this.visible = visible;
  }

  /** The chat shows another session (or none). */
  setSession(id: string | null) {
    if (id === this.session) return;
    this.session = id;
    this.deps.report(id, this.visible);
    this.read();
  }

  /** The tab was hidden or shown. */
  setVisible(visible: boolean) {
    if (visible === this.visible) return;
    this.visible = visible;
    this.deps.report(this.session, visible);
    if (visible) this.read();
  }

  /** The window got the focus back. */
  focused() {
    this.read();
  }

  /** Something unread may have arrived for the session on screen. */
  poke() {
    this.read();
  }

  /** The server forgets a focus it does not hear about again. */
  heartbeat() {
    if (this.session && this.visible) this.deps.report(this.session, true);
  }

  dispose() {
    this.deps.report(null, false);
    this.session = null;
  }

  private read() {
    const id = this.session;
    if (id && this.visible && this.deps.hasUnread(id)) void this.deps.markRead(id).catch(() => {});
  }
}
