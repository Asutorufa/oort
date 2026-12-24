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
import { useState } from "react";
import { catalogLogoUrl } from "../api/modelCatalog";
import { isColored } from "./logoColor";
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
  const generic = (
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
  if (!vendor || vendor === "mock" || vendor === "custom" || vendor === "acp") return generic;
  return <CatalogLogo key={vendor} vendor={vendor} size={size} />;
}

/** A logo of the models.dev catalog. Nearly all are one-color and painted like the built-in ones; the rest are shown as they are. */
function CatalogLogo({ vendor, size }: { vendor: string; size: number }) {
  const [state, setState] = useState<"loading" | "mono" | "color" | "none">("loading");
  if (state === "none") {
    return (
      <span className="provider-icon vendor-letter" aria-hidden="true" style={{ width: size, height: size, fontSize: size * 0.8 }}>
        {vendor[0].toUpperCase()}
      </span>
    );
  }
  const src = catalogLogoUrl(vendor);
  const mask = `url("${src}") center / contain no-repeat`;
  if (state === "mono") return <span className="provider-icon mono-logo" aria-hidden="true" style={{ width: size, height: size, mask, WebkitMask: mask }} />;
  if (state === "color") return <img className="provider-icon" src={src} alt="" width={size} height={size} />;
  const loaded = () =>
    fetch(src)
      .then((r) => r.text())
      .then((svg) => setState(isColored(svg) ? "color" : "mono"))
      .catch(() => setState("none"));
  // Fetched as an image, never as markup, and only once it is scrolled to.
  return (
    <span className="provider-icon catalog-logo" aria-hidden="true" style={{ width: size, height: size }}>
      <img src={src} alt="" loading="lazy" width={size} height={size} onLoad={loaded} onError={() => setState("none")} />
    </span>
  );
}
