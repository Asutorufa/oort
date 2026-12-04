import { request } from "./client";

export type TrayMode = "auto" | "on" | "off";
export type SignalStatus = "ok" | "warn" | "skipped";
export type TrayIconState = "idle" | "active" | "needs_approval";

export interface DesktopSettings {
  tray_mode: TrayMode;
  background_mode: boolean;
  launch_at_login: boolean;
  open_browser_on_launch: boolean;
}

export interface DesktopRuntimeState {
  active: boolean;
  effective_mode: TrayMode;
  cli_override?: TrayMode;
  env_override?: TrayMode;
  server_url: string;
  tray_feature_compiled: boolean;
}

export interface ProbeSignal {
  name: string;
  status: SignalStatus;
  detail: string;
}

export interface DesktopProbeResult {
  available: boolean;
  platform: string;
  backend: string;
  tray_feature_compiled: boolean;
  reason?: string;
  signals: ProbeSignal[];
}

export interface TraySessionItem {
  id: string;
  title: string;
  tool_name?: string;
  url: string;
}

export interface TraySnapshot {
  state: TrayIconState;
  tooltip: string;
  server_url: string;
  running_count: number;
  waiting_approval_count: number;
  waiting_approval: TraySessionItem[];
  running_sessions: TraySessionItem[];
}

export interface DesktopStatus {
  settings: DesktopSettings;
  runtime: DesktopRuntimeState;
  probe: DesktopProbeResult;
  snapshot: TraySnapshot;
  warning?: string;
}

export const desktop = {
  status: () => request<DesktopStatus>("/api/desktop"),
  save: (settings: DesktopSettings) =>
    request<DesktopStatus>("/api/desktop", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  probe: () =>
    request<DesktopStatus>("/api/desktop/probe", {
      method: "POST",
      body: JSON.stringify({}),
    }),
};
