/** Animated avatar packs of bots (#328). Every change answers with the preset as it is then. */
import type { PackManifest, PackSlot } from "../lib/avatarPack";
import { ApiError, request } from "./client";
import type { Preset } from "./types";

const base = (id: string) => `/bots/${encodeURIComponent(id)}/avatar`;

async function send(method: "PUT" | "POST", path: string, file: Blob): Promise<Preset> {
  const res = await fetch(`/api${path}`, { method, body: file });
  if (!res.ok) {
    const err = await res.json().catch(() => ({ error: res.statusText }));
    throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
  }
  return res.json();
}

export const avatarPacks = {
  /** `null`: the bot has none. One it does not use now is there too. */
  manifest: async (id: string, signal?: AbortSignal): Promise<PackManifest | null> => {
    try {
      return await request<PackManifest>("GET", `${base(id)}/manifest`, undefined, signal);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  },
  put: (id: string, slot: PackSlot, file: Blob) => send("PUT", `${base(id)}/${slot}`, file),
  remove: (id: string, slot: PackSlot) => request<Preset>("DELETE", `${base(id)}/${slot}`),
  clear: (id: string) => request<Preset>("DELETE", base(id)),
  patch: (id: string, body: { background?: string; active?: true }) => request<Preset>("PATCH", `${base(id)}/manifest`, body),
  importZip: (id: string, zip: Blob) => send("POST", `${base(id)}/import`, zip),
};
