import { ApiError, request } from "./client";

/** Inbound authentication (#108). */
export type AuthMode = "none" | "password" | "token" | "proxy";

export interface AuthStatus {
  auth_required: boolean;
  authenticated: boolean;
  mode: AuthMode;
  /** What the login form may offer. */
  methods: ("password" | "token")[];
}

export interface AuthConfig {
  mode: AuthMode;
  auth_required: boolean;
  password_configured: boolean;
  cli_tokens: number;
  proxy_header: string | null;
  trusted_proxies: string[];
  session_ttl_days: number;
  listen: string | null;
  via: "open" | "session" | "token" | "proxy";
  proxy_user: string | null;
}

export interface LoginSession {
  id: string;
  user_agent: string | null;
  ip: string | null;
  created_at: number;
  last_seen_at: number;
  expires_at: number;
  current: boolean;
}

export interface ApiToken {
  id: string;
  name: string;
  prefix: string;
  created_at: number;
  last_used_at: number | null;
  expires_at: number | null;
}

export interface CreatedApiToken extends ApiToken {
  /** The secret, shown once. */
  token: string;
}

/** A refused sign-in; `retryAfter` (seconds) when rate-limited. */
export class LoginError extends ApiError {
  constructor(
    message: string,
    status: number,
    readonly retryAfter: number | null,
  ) {
    super(message, status);
  }
}

export const auth = {
  status: () => request<AuthStatus>("GET", "/auth/status"),
  login: async (body: { password: string } | { token: string }): Promise<AuthStatus> => {
    const res = await fetch("/api/auth/login", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      const retry = Number(res.headers.get("retry-after") ?? data.retry_after);
      throw new LoginError(data.error ?? `HTTP ${res.status}`, res.status, Number.isFinite(retry) && retry > 0 ? retry : null);
    }
    return data as AuthStatus;
  },
  logout: () => request<void>("POST", "/auth/logout"),
  logoutAll: () => request<{ revoked: number }>("POST", "/auth/logout-all"),
  config: () => request<AuthConfig>("GET", "/auth/config"),
  sessions: () => request<LoginSession[]>("GET", "/auth/sessions"),
  revokeSession: (id: string) => request<void>("DELETE", `/auth/sessions/${encodeURIComponent(id)}`),
  tokens: () => request<ApiToken[]>("GET", "/auth/tokens"),
  createToken: (name: string, expiresInDays: number | null) =>
    request<CreatedApiToken>("POST", "/auth/tokens", { name, expires_in_days: expiresInDays ?? undefined }),
  revokeToken: (id: string) => request<void>("DELETE", `/auth/tokens/${encodeURIComponent(id)}`),
};
