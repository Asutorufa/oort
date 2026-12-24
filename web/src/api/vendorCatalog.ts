import type { CatalogVendor } from "./modelCatalog";
import type { BuiltinVendor, ProviderKind, Vendor } from "./types";

export type ServerToolCapability = "web_search" | "url_context" | "code_execution" | "file_search";

export type RegionId = "global" | "cn";

export interface SearchEngineOption {
  value: string;
  label: string;
}

export interface RegionOption {
  id: RegionId;
  /** Hostname displayed next to the region label and used to infer the active region from `base_url`. */
  host: string;
  baseUrl: string;
  /** Optional provider-specific web search engines available in this region (first entry is the default). */
  searchEngines?: SearchEngineOption[];
}

export interface ProtocolOption {
  kind: ProviderKind;
  label: string;
  recommended?: boolean;
  defaultBaseUrl: string;
  regions?: RegionOption[];
  serverTools: Partial<Record<ServerToolCapability, string>>;
}

export interface VendorPreset {
  id: Vendor;
  name: string;
  sub: string;
  defaultModel: string;
  env: string;
  apiKeyOptional?: boolean;
  baseRequired?: boolean;
  protocols: ProtocolOption[];
}

export const VENDOR_PRESETS: (VendorPreset & { id: BuiltinVendor })[] = [
  {
    id: "openai",
    name: "OpenAI",
    sub: "GPT / o-series",
    defaultModel: "gpt-5.1",
    env: "OPENAI_API_KEY",
    protocols: [
      {
        kind: "openai",
        label: "Responses API",
        recommended: true,
        defaultBaseUrl: "https://api.openai.com/v1",
        serverTools: {
          web_search: "web_search",
          code_execution: "code_interpreter",
          file_search: "file_search",
        },
      },
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        defaultBaseUrl: "https://api.openai.com/v1",
        serverTools: {
          web_search: "web_search_options",
        },
      },
    ],
  },
  {
    id: "anthropic",
    name: "Anthropic",
    sub: "Claude",
    defaultModel: "claude-sonnet-4-5",
    env: "ANTHROPIC_API_KEY",
    protocols: [
      {
        kind: "anthropic",
        label: "Messages API",
        recommended: true,
        defaultBaseUrl: "https://api.anthropic.com",
        serverTools: {
          web_search: "web_search_20250305",
          url_context: "web_fetch_20250910",
          code_execution: "code_execution_20250825",
        },
      },
    ],
  },
  {
    id: "gemini",
    name: "Gemini",
    sub: "Google AI Studio",
    defaultModel: "gemini-2.5-flash",
    env: "GEMINI_API_KEY",
    protocols: [
      {
        kind: "gemini",
        label: "Gemini API",
        recommended: true,
        defaultBaseUrl: "https://generativelanguage.googleapis.com/v1beta",
        serverTools: {
          web_search: "google_search",
          url_context: "url_context",
          code_execution: "code_execution",
        },
      },
    ],
  },
  {
    id: "deepseek",
    name: "DeepSeek",
    sub: "deepseek-flash",
    defaultModel: "deepseek-flash",
    env: "DEEPSEEK_API_KEY",
    protocols: [
      {
        kind: "openai",
        label: "Responses API",
        recommended: true,
        defaultBaseUrl: "https://api.deepseek.com",
        serverTools: {
          web_search: "deepseek_web_search",
          url_context: "deepseek_read_url",
        },
      },
      {
        kind: "anthropic",
        label: "Anthropic API",
        defaultBaseUrl: "https://api.deepseek.com/anthropic",
        serverTools: {
          web_search: "deepseek_web_search",
          url_context: "deepseek_read_url",
        },
      },
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        defaultBaseUrl: "https://api.deepseek.com",
        serverTools: {
          web_search: "deepseek_web_search",
          url_context: "deepseek_read_url",
        },
      },
    ],
  },
  {
    id: "openrouter",
    name: "OpenRouter",
    sub: "Multi-model router",
    defaultModel: "openai/gpt-4o",
    env: "OPENROUTER_API_KEY",
    protocols: [
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        recommended: true,
        defaultBaseUrl: "https://openrouter.ai/api/v1",
        serverTools: {
          web_search: "openrouter:web_search",
          url_context: "openrouter:web_fetch",
        },
      },
      {
        kind: "openai",
        label: "Responses API",
        defaultBaseUrl: "https://openrouter.ai/api/v1",
        serverTools: {
          web_search: "openrouter:web_search",
          url_context: "openrouter:web_fetch",
        },
      },
    ],
  },
  {
    id: "qwen",
    name: "Qwen",
    sub: "DashScope",
    defaultModel: "qwen-max",
    env: "DASHSCOPE_API_KEY",
    protocols: [
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        recommended: true,
        defaultBaseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        regions: [
          {
            id: "cn",
            host: "dashscope.aliyuncs.com",
            baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
          },
          {
            id: "global",
            host: "dashscope-intl.aliyuncs.com",
            baseUrl: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
          },
        ],
        serverTools: {
          web_search: "enable_search",
        },
      },
      {
        kind: "openai",
        label: "Responses API",
        defaultBaseUrl: "https://dashscope.aliyuncs.com/api/v2/apps/protocols/compatible-mode/v1",
        regions: [
          {
            id: "cn",
            host: "dashscope.aliyuncs.com",
            baseUrl: "https://dashscope.aliyuncs.com/api/v2/apps/protocols/compatible-mode/v1",
          },
          {
            id: "global",
            host: "dashscope-intl.aliyuncs.com",
            baseUrl: "https://dashscope-intl.aliyuncs.com/api/v2/apps/protocols/compatible-mode/v1",
          },
        ],
        serverTools: {
          web_search: "web_search",
          url_context: "web_extractor",
          code_execution: "code_interpreter",
        },
      },
    ],
  },
  {
    id: "ollama",
    name: "Ollama",
    sub: "Local models",
    defaultModel: "llama3.1:8b",
    env: "OLLAMA_API_KEY",
    apiKeyOptional: true,
    protocols: [
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        recommended: true,
        defaultBaseUrl: "http://localhost:11434/v1",
        serverTools: {},
      },
    ],
  },
  {
    id: "zai",
    name: "GLM",
    sub: "Z.ai / BigModel",
    defaultModel: "glm-5.3",
    env: "ZAI_API_KEY",
    protocols: [
      {
        kind: "openai",
        label: "Responses API",
        recommended: true,
        defaultBaseUrl: "https://api.z.ai/api/v1",
        regions: [
          {
            id: "global",
            host: "api.z.ai",
            baseUrl: "https://api.z.ai/api/v1",
          },
          {
            id: "cn",
            host: "open.bigmodel.cn",
            baseUrl: "https://open.bigmodel.cn/api/v1",
          },
        ],
        serverTools: {
          web_search: "web_search",
        },
      },
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        defaultBaseUrl: "https://api.z.ai/api/paas/v4",
        regions: [
          {
            id: "global",
            host: "api.z.ai",
            baseUrl: "https://api.z.ai/api/paas/v4",
            searchEngines: [{ value: "search-prime", label: "search-prime" }],
          },
          {
            id: "cn",
            host: "open.bigmodel.cn",
            baseUrl: "https://open.bigmodel.cn/api/paas/v4",
            searchEngines: [
              { value: "search_std", label: "search_std" },
              { value: "search_pro", label: "search_pro" },
              { value: "search_pro_sogou", label: "search_pro_sogou" },
              { value: "search_pro_quark", label: "search_pro_quark" },
            ],
          },
        ],
        serverTools: {
          web_search: "web_search",
        },
      },
      {
        kind: "anthropic",
        label: "Coding Plan (Anthropic)",
        defaultBaseUrl: "https://api.z.ai/api/anthropic",
        regions: [
          {
            id: "global",
            host: "api.z.ai",
            baseUrl: "https://api.z.ai/api/anthropic",
          },
          {
            id: "cn",
            host: "open.bigmodel.cn",
            baseUrl: "https://open.bigmodel.cn/api/anthropic",
          },
        ],
        serverTools: {},
      },
    ],
  },
  {
    id: "xai",
    name: "xAI",
    sub: "Grok",
    defaultModel: "grok-4",
    env: "XAI_API_KEY",
    protocols: [
      {
        kind: "openai",
        label: "Responses API",
        recommended: true,
        defaultBaseUrl: "https://api.x.ai/v1",
        serverTools: {
          web_search: "web_search",
          code_execution: "code_execution",
          file_search: "file_search",
        },
      },
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        defaultBaseUrl: "https://api.x.ai/v1",
        serverTools: {},
      },
    ],
  },
  {
    id: "minimax",
    name: "MiniMax",
    sub: "M-series",
    defaultModel: "MiniMax-M3",
    env: "MINIMAX_API_KEY",
    protocols: [
      {
        kind: "anthropic",
        label: "Anthropic API",
        recommended: true,
        defaultBaseUrl: "https://api.minimax.io/anthropic",
        regions: [
          {
            id: "global",
            host: "api.minimax.io",
            baseUrl: "https://api.minimax.io/anthropic",
          },
          {
            id: "cn",
            host: "api.minimaxi.com",
            baseUrl: "https://api.minimaxi.com/anthropic",
          },
        ],
        serverTools: {
          web_search: "web_search_20250305",
        },
      },
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        defaultBaseUrl: "https://api.minimax.io/v1",
        regions: [
          {
            id: "global",
            host: "api.minimax.io",
            baseUrl: "https://api.minimax.io/v1",
          },
          {
            id: "cn",
            host: "api.minimaxi.com",
            baseUrl: "https://api.minimaxi.com/v1",
          },
        ],
        serverTools: {},
      },
    ],
  },
  {
    id: "kimi",
    name: "Kimi",
    sub: "Moonshot AI",
    defaultModel: "kimi-k3",
    env: "MOONSHOT_API_KEY",
    protocols: [
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        recommended: true,
        defaultBaseUrl: "https://api.moonshot.ai/v1",
        regions: [
          {
            id: "global",
            host: "api.moonshot.ai",
            baseUrl: "https://api.moonshot.ai/v1",
          },
          {
            id: "cn",
            host: "api.moonshot.cn",
            baseUrl: "https://api.moonshot.cn/v1",
          },
        ],
        serverTools: {},
      },
      {
        kind: "anthropic",
        label: "Kimi Coding (Anthropic)",
        defaultBaseUrl: "https://api.kimi.com/coding",
        serverTools: {},
      },
    ],
  },
  {
    id: "opencode_zen",
    name: "OpenCode Zen",
    sub: "Multi-model",
    defaultModel: "claude-sonnet-4-5",
    env: "OPENCODE_API_KEY",
    protocols: [
      {
        kind: "openai_compatible",
        label: "Auto (per model)",
        recommended: true,
        defaultBaseUrl: "https://opencode.ai/zen/v1",
        serverTools: {},
      },
    ],
  },
  {
    id: "opencode_go",
    name: "OpenCode Go",
    sub: "Multi-model",
    defaultModel: "glm-5.3",
    env: "OPENCODE_API_KEY",
    protocols: [
      {
        kind: "openai_compatible",
        label: "Auto (per model)",
        recommended: true,
        defaultBaseUrl: "https://opencode.ai/zen/go/v1",
        serverTools: {},
      },
    ],
  },
  {
    id: "command_code",
    name: "Command Code",
    sub: "Multi-model",
    defaultModel: "claude-sonnet-4-5",
    env: "COMMAND_CODE_API_KEY",
    protocols: [
      {
        kind: "openai_compatible",
        label: "Auto (per model)",
        recommended: true,
        defaultBaseUrl: "https://api.commandcode.ai/provider/v1",
        serverTools: {},
      },
    ],
  },
  {
    id: "azure",
    name: "Azure OpenAI",
    sub: "Microsoft Foundry",
    defaultModel: "gpt-5.1",
    env: "AZURE_OPENAI_API_KEY",
    baseRequired: true,
    protocols: [
      {
        kind: "openai",
        label: "Responses API",
        recommended: true,
        defaultBaseUrl: "",
        serverTools: {
          web_search: "web_search",
          code_execution: "code_interpreter",
          file_search: "file_search",
        },
      },
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        defaultBaseUrl: "",
        serverTools: {},
      },
    ],
  },
  {
    id: "cloudflare_workers_ai",
    name: "Workers AI",
    sub: "Cloudflare",
    defaultModel: "@cf/meta/llama-4-scout-17b-16e-instruct",
    env: "CLOUDFLARE_API_TOKEN",
    baseRequired: true,
    protocols: [
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        recommended: true,
        defaultBaseUrl: "",
        serverTools: {},
      },
    ],
  },
  {
    id: "custom",
    name: "Custom",
    sub: "Any endpoint",
    defaultModel: "",
    env: "CUSTOM_API_KEY",
    baseRequired: true,
    protocols: [
      {
        kind: "openai_compatible",
        label: "Chat Completions",
        recommended: true,
        defaultBaseUrl: "",
        serverTools: {},
      },
      {
        kind: "openai",
        label: "Responses API",
        defaultBaseUrl: "",
        serverTools: {},
      },
      {
        kind: "anthropic",
        label: "Anthropic",
        defaultBaseUrl: "",
        serverTools: {},
      },
      {
        kind: "gemini",
        label: "Gemini",
        defaultBaseUrl: "",
        serverTools: {},
      },
    ],
  },
];

export function getVendorPreset(vendor: Vendor): VendorPreset {
  return VENDOR_PRESETS.find((v) => v.id === vendor) ?? VENDOR_PRESETS[VENDOR_PRESETS.length - 1];
}

export const isBuiltin = (vendor: Vendor): vendor is BuiltinVendor => VENDOR_PRESETS.some((v) => v.id === vendor);

/** A vendor of the models.dev catalog, in the form of the built-in ones. */
export function catalogPreset(v: CatalogVendor): VendorPreset {
  const known = getVendorPreset("custom").protocols;
  return {
    id: v.id,
    name: v.name,
    sub: "",
    defaultModel: v.default_model ?? "",
    env: v.env ?? "API_KEY",
    protocols: v.kinds.flatMap((kind, i) => {
      const p = known.find((k) => k.kind === kind);
      return p ? [{ ...p, recommended: i === 0, defaultBaseUrl: v.base_url }] : [];
    }),
  };
}

export function getProtocolOption(vendor: Vendor, kind: ProviderKind | string): ProtocolOption | null {
  const preset = getVendorPreset(vendor);
  return preset.protocols.find((p) => p.kind === kind) ?? null;
}

export function supportsWebSearch(vendor: Vendor | undefined, kind: ProviderKind | string): boolean {
  if (!vendor) return false;
  const proto = getProtocolOption(vendor, kind);
  return !!proto?.serverTools.web_search;
}

/** Infer which region option matches `baseUrl` (empty URL maps to the protocol's default region). */
export function detectRegion(proto: ProtocolOption, baseUrl: string): RegionOption | null {
  const regions = proto.regions;
  if (!regions?.length) return null;
  const trimmed = baseUrl.trim();
  if (!trimmed) {
    return regions.find((r) => r.baseUrl === proto.defaultBaseUrl) ?? regions[0];
  }
  const exact = regions.find((r) => r.baseUrl === trimmed);
  if (exact) return exact;
  try {
    const host = new URL(trimmed).hostname.toLowerCase();
    const byHost = regions.find((r) => {
      const target = r.host.toLowerCase();
      return host === target || host.endsWith(`.${target}`);
    });
    if (byHost) return byHost;
  } catch {
    // Non-URL input; fall through to null.
  }
  return null;
}

/** Search engine choices for the active protocol/region, or all region engines if using a custom proxy URL. */
export function getSearchEngines(proto: ProtocolOption, activeRegion: RegionOption | null): SearchEngineOption[] {
  if (activeRegion?.searchEngines?.length) return activeRegion.searchEngines;
  if (!proto.regions?.length) return [];
  const seen = new Set<string>();
  const all: SearchEngineOption[] = [];
  for (const r of proto.regions) {
    for (const e of r.searchEngines ?? []) {
      if (!seen.has(e.value)) {
        seen.add(e.value);
        all.push(e);
      }
    }
  }
  return all;
}
