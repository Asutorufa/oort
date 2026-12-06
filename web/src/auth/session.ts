/**
 * Session expiry (#108): any `/api` answer of 401 (outside `/api/auth/*`) announces
 * [`UNAUTHORIZED`], and the auth gate swaps the app for the login screen. Unmounting the app
 * stops its polling, SSE streams and sockets, so an expired session never turns into a
 * reconnect storm.
 */

export const UNAUTHORIZED = "oort:unauthorized";

let installed = false;

function apiPath(input: RequestInfo | URL): string | null {
  try {
    const raw = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const url = new URL(raw, window.location.href);
    return url.origin === window.location.origin ? url.pathname : null;
  } catch {
    return null;
  }
}

/** Wraps `window.fetch` once, so every API call (not only `request`) reports expiry. */
export function installAuthInterceptor() {
  if (installed || typeof window === "undefined") return;
  installed = true;
  const original = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const res = await original(input, init);
    if (res.status === 401) {
      const path = apiPath(input);
      if (path?.startsWith("/api/") && !path.startsWith("/api/auth/")) {
        window.dispatchEvent(new Event(UNAUTHORIZED));
      }
    }
    return res;
  };
}

/**
 * For transports that can't see status codes (EventSource, WebSocket): asks the server whether
 * this browser is still signed in, and announces expiry if not. Resolves `true` when signed in
 * (or when the check itself failed, e.g. the server is down).
 */
export async function stillSignedIn(): Promise<boolean> {
  try {
    const res = await fetch("/api/auth/status");
    if (!res.ok) return true;
    const st = await res.json();
    if (st.auth_required && !st.authenticated) {
      window.dispatchEvent(new Event(UNAUTHORIZED));
      return false;
    }
  } catch {
    // Offline: the stream's own retry handles it.
  }
  return true;
}
