import { request } from "./client";

/** Command sandbox (#103): `Settings → Sandbox`. */
export type SandboxDriverKind = "auto" | "seatbelt" | "bwrap" | "srt" | "docker" | "none";
export type SandboxDefaultNetwork = "disabled" | "allow_domains" | "full";

export interface SandboxSettings {
  driver: SandboxDriverKind;
  network: SandboxDefaultNetwork;
  auto_approve_offline: boolean;
  allow_local_binding: boolean;
  extra_writable: string[];
  extra_deny_read: string[];
  extra_deny_write: string[];
  allowed_domains: string[];
  srt_path: string | null;
  docker_binary: string | null;
  docker_image: string;
}

export interface SandboxCapabilities {
  filesystem: boolean;
  network: boolean;
  domain_filter: boolean;
}

export type SandboxAvailability =
  | { status: "available"; path: string | null; detail: string | null }
  | { status: "unavailable"; reason: string; hint: string | null };

export interface SandboxDriverStatus {
  kind: SandboxDriverKind;
  driver: string;
  capabilities: SandboxCapabilities;
  availability: SandboxAvailability;
}

export interface SandboxStatus {
  settings: SandboxSettings;
  active: { driver: string; enforcing: boolean; capabilities: SandboxCapabilities; availability: SandboxAvailability };
  drivers: SandboxDriverStatus[];
  platform: string;
  default_deny_read: string[];
  default_deny_write: string[];
  temp_dir: string;
}

export const sandbox = {
  get: () => request<SandboxStatus>("GET", "/sandbox"),
  save: (settings: SandboxSettings) => request<SandboxStatus>("PUT", "/sandbox", settings),
  probe: () => request<SandboxStatus>("POST", "/sandbox/probe"),
};

export { parseSandboxRun, type SandboxRun } from "../lib/sandboxRun";
