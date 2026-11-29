import anthropic from "@lobehub/icons-static-svg/icons/anthropic.svg";
import azure from "@lobehub/icons-static-svg/icons/azure-color.svg";
import cloudflare from "@lobehub/icons-static-svg/icons/cloudflare-color.svg";
import commandcode from "@lobehub/icons-static-svg/icons/commandcode.svg";
import deepseek from "@lobehub/icons-static-svg/icons/deepseek-color.svg";
import gemini from "@lobehub/icons-static-svg/icons/gemini-color.svg";
import grok from "@lobehub/icons-static-svg/icons/grok.svg";
import kimi from "@lobehub/icons-static-svg/icons/kimi.svg";
import minimax from "@lobehub/icons-static-svg/icons/minimax-color.svg";
import ollama from "@lobehub/icons-static-svg/icons/ollama.svg";
import openai from "@lobehub/icons-static-svg/icons/openai.svg";
import opencode from "@lobehub/icons-static-svg/icons/opencode.svg";
import openrouter from "@lobehub/icons-static-svg/icons/openrouter.svg";
import qwen from "@lobehub/icons-static-svg/icons/qwen-color.svg";
import zhipu from "@lobehub/icons-static-svg/icons/zhipu-color.svg";

/**
 * Brand logos (Lobe Icons). `color` logos are drawn as images; one-color logos are used as a
 * mask and painted with `currentColor`, so they stay visible in light and dark.
 */
const LOGOS: Record<string, { src: string; color?: true }> = {
  openai: { src: openai },
  anthropic: { src: anthropic },
  gemini: { src: gemini, color: true },
  deepseek: { src: deepseek, color: true },
  openrouter: { src: openrouter },
  qwen: { src: qwen, color: true },
  ollama: { src: ollama },
  zai: { src: zhipu, color: true },
  xai: { src: grok },
  minimax: { src: minimax, color: true },
  kimi: { src: kimi },
  opencode_zen: { src: opencode },
  opencode_go: { src: opencode },
  command_code: { src: commandcode },
  azure: { src: azure, color: true },
  cloudflare_workers_ai: { src: cloudflare, color: true },
};

/** The one way to show which provider something belongs to. */
export function ProviderIcon({ vendor, size = 16 }: { vendor: string | null | undefined; size?: number }) {
  const logo = vendor ? LOGOS[vendor] : undefined;
  const box = { width: size, height: size };
  if (logo?.color) return <img className="provider-icon" src={logo.src} alt="" style={box} />;
  if (logo) {
    const mask = `url("${logo.src}") center / contain no-repeat`;
    return <span className="provider-icon mono-logo" aria-hidden="true" style={{ ...box, mask, WebkitMask: mask }} />;
  }
  // No brand: the offline mock, or an endpoint of the user's own.
  return (
    <svg className="provider-icon" style={box} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {vendor === "mock" ? (
        <rect x="4" y="4" width="16" height="16" rx="4" strokeDasharray="3 3" />
      ) : (
        <>
          <rect x="3.5" y="5" width="17" height="11" rx="2" />
          <path d="M8 20h8M12 16v4M7.5 9.5l2 1.5-2 1.5M12 12.5h4" />
        </>
      )}
    </svg>
  );
}
