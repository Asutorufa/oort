import { useEffect, useState } from "react";
import { errorText } from "../api";
import type { CanvasThemeTokens } from "../components/canvas/srcdoc";
import { getCachedMermaidSvg, mermaidCacheKey, renderMermaid } from "../lib/mermaid";
import type { ThemeName } from "../theme/ThemeProvider";

export interface UseMermaidSvgOptions {
  enabled: boolean;
  code: string;
  mode: "light" | "dark";
  theme: ThemeName;
  tokens: CanvasThemeTokens;
  idPrefix: string;
}

export interface UseMermaidSvgResult {
  svg: string | null;
  error: string | null;
  loading: boolean;
}

/**
 * Compiles Mermaid source into SVG with synchronous LRU cache lookup and strict key matching,
 * so switching items/versions/themes never briefly renders the previous diagram's SVG.
 */
export function useMermaidSvg({
  enabled,
  code,
  mode,
  theme,
  tokens,
  idPrefix,
}: UseMermaidSvgOptions): UseMermaidSvgResult {
  const active = enabled && code.trim().length > 0;
  const cacheKey = active ? mermaidCacheKey(mode, theme, code) : null;
  const cached = cacheKey ? getCachedMermaidSvg(cacheKey) : null;

  const [result, setResult] = useState<{
    key: string;
    svg: string | null;
    error: string | null;
  } | null>(null);

  useEffect(() => {
    if (!active || !cacheKey) return;
    if (getCachedMermaidSvg(cacheKey) !== null) return;

    let cancelled = false;
    void renderMermaid({
      code,
      cacheKey,
      idPrefix,
      isCancelled: () => cancelled,
      themeVariables: {
        // Mermaid picks readable label colors from the backgrounds, so they are the real ones.
        background: tokens.bg,
        edgeLabelBackground: tokens.bg,
        darkMode: mode === "dark",
        primaryColor: tokens.surface,
        primaryTextColor: tokens.text,
        primaryBorderColor: tokens.border,
        lineColor: tokens.textMuted,
        textColor: tokens.text,
        mainBkg: tokens.surface,
        nodeBorder: tokens.border,
        activeTaskBkgColor: tokens.accent,
        activeTaskBorderColor: tokens.accent,
      },
    })
      .then((svg) => {
        if (!cancelled) {
          setResult({ key: cacheKey, svg, error: null });
        }
      })
      .catch((e) => {
        if (!cancelled) {
          setResult({ key: cacheKey, svg: null, error: errorText(e) });
        }
      });

    return () => {
      cancelled = true;
    };
  }, [active, cacheKey, code, idPrefix, mode, tokens]);

  if (!active || !cacheKey) {
    return { svg: null, error: null, loading: false };
  }
  if (cached !== null) {
    return { svg: cached, error: null, loading: false };
  }
  if (result && result.key === cacheKey) {
    return { svg: result.svg, error: result.error, loading: false };
  }
  return { svg: null, error: null, loading: true };
}
