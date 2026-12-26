/** The models.dev catalog: vendors beyond the built-in ones, and what models take (#301). */

import { request } from "./client";
import type { ProviderInput, ProviderKind, ReasoningEffort } from "./types";

export interface CatalogVendor {
  id: string;
  name: string;
  base_url: string;
  /** The recommended one first. */
  kinds: ProviderKind[];
  env: string | null;
  doc: string | null;
  default_model: string | null;
}

export interface CatalogVendors {
  vendors: CatalogVendor[];
  /** Whether newer catalogs are fetched at all. */
  online: boolean;
  /** Unix ms of the last check; null while the one that came with Oort is used. */
  checked_at: number | null;
}

export interface CatalogModel {
  id: string;
  name: string;
  context_window: number | null;
  max_output_tokens: number | null;
}

export interface ThinkingInfo {
  /** What to offer beside `default`; empty when there is nothing to choose. */
  options: ReasoningEffort[];
  /** The one level in `options` means "on". */
  switch: boolean;
  /** What is sent for each saved setting: one of `options`, or `default`. */
  sent: Partial<Record<ReasoningEffort, ReasoningEffort>>;
}

export interface ModelInfo {
  context_window: number | null;
  max_output_tokens: number | null;
  supports_vision?: boolean | null;
  thinking: ThinkingInfo;
}

export const modelCatalog = {
  vendors: () => request<CatalogVendors>("GET", "/catalog/vendors"),
  refresh: () => request<CatalogVendors>("POST", "/catalog/refresh"),
  models: (vendor: string, baseUrl?: string) =>
    request<CatalogModel[]>("GET", `/catalog/models?${new URLSearchParams({ vendor, ...(baseUrl ? { base_url: baseUrl } : {}) })}`),
  /** A model of a saved provider, with the unsaved changes of its form; `id` null: an unsaved form. */
  modelInfo: (id: string | null, model: string, input?: ProviderInput) => {
    const path = `/providers${id ? `/${id}` : ""}/model-info?model=${encodeURIComponent(model)}`;
    return input ? request<ModelInfo>("POST", path, input) : request<ModelInfo>("GET", path);
  },
};

export const catalogLogoUrl = (vendor: string) => `/api/catalog/vendors/${encodeURIComponent(vendor)}/logo`;
