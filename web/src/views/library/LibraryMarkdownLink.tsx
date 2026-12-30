import { useContext, useMemo, useRef, useState, type ComponentProps, type MouseEvent } from "react";
import { getCachedLibraryItem, library, type LibraryItemDetail } from "../../api";
import { ExternalLinkIcon, LayersIcon, Spinner } from "../../brand/Icons";
import { Markdown } from "../../components/chat/LazyMarkdown";
import { Popover } from "../../components/ui";
import { navigate } from "../../hooks/useHashRoute";
import { useHoverCard } from "../../hooks/useHoverCard";
import { useT } from "../../i18n";
import { formatLibraryExcerpt } from "../../lib/libraryExcerpt";
import { extractLibrarySection, type ParsedLibraryHref } from "../../lib/libraryLinks";
import { getCachedMermaidSvg, mermaidCacheKey } from "../../lib/mermaid";
import { useTheme } from "../../theme/ThemeProvider";
import {
  InLibraryPreviewContext,
  setPendingLibraryAnchor,
  useLibraryLinkHandler,
} from "./LibraryLinkContext";

/**
 * Renders a standard Markdown `[label](library:<id>#...)` link with a live hover preview card
 * and click-to-jump navigation to the referenced article or section.
 */
export function LibraryMarkdownLink({
  parsed,
  children,
  onClick,
  ...rest
}: Omit<ComponentProps<"a">, "href"> & { parsed: ParsedLibraryHref }) {
  const t = useT();
  const { mode, theme } = useTheme();
  const inPreview = useContext(InLibraryPreviewContext);
  const openTarget = useLibraryLinkHandler();
  const anchorRef = useRef<HTMLAnchorElement>(null);
  const card = useHoverCard();
  const [state, setState] = useState<{ item?: LibraryItemDetail; error?: boolean } | null>(() => {
    const cached = getCachedLibraryItem(parsed.id);
    return cached ? { item: cached } : null;
  });
  const loadingRef = useRef(false);

  const ensureLoaded = () => {
    const cached = getCachedLibraryItem(parsed.id);
    if (cached) {
      setState((prev) =>
        prev?.item?.id === cached.id && prev.item.updated_at === cached.updated_at ? prev : { item: cached },
      );
      return;
    }
    if (loadingRef.current) return;
    loadingRef.current = true;
    void library
      .getItem(parsed.id)
      .then((item) => setState({ item }))
      .catch(() => setState({ error: true }))
      .finally(() => {
        loadingRef.current = false;
      });
  };

  const handleOpen = (e: MouseEvent<HTMLAnchorElement | HTMLButtonElement>) => {
    if ("button" in e && e.button !== 0) return;
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    card.close();
    const target = {
      id: parsed.id,
      heading: parsed.heading,
      lineStart: parsed.lineStart,
      lineEnd: parsed.lineEnd,
    };
    if (openTarget) {
      openTarget(target);
      return;
    }
    setPendingLibraryAnchor(target);
    navigate("library", parsed.id);
  };

  const item = state?.item;
  const section = useMemo(() => {
    if (!item || item.kind !== "markdown") return null;
    return extractLibrarySection(item.content, parsed, 900);
  }, [item, parsed]);

  const cachedMermaid = useMemo(() => {
    if (!item || item.kind !== "mermaid") return null;
    return getCachedMermaidSvg(mermaidCacheKey(mode, theme, item.content));
  }, [item, mode, theme]);

  const sectionBadge = parsed.heading
    ? `#${parsed.heading}`
    : parsed.lineStart != null
      ? parsed.lineEnd && parsed.lineEnd > parsed.lineStart
        ? `L${parsed.lineStart}–L${parsed.lineEnd}`
        : `L${parsed.lineStart}`
      : null;

  return (
    <>
      <a
        {...rest}
        ref={anchorRef}
        href={`#library/${encodeURIComponent(parsed.id)}`}
        className={`lib-ref-link ${rest.className ?? ""}`.trim()}
        onMouseEnter={() => {
          if (inPreview) return;
          card.show();
          ensureLoaded();
        }}
        onMouseLeave={() => {
          if (!inPreview) card.hide();
        }}
        onFocus={() => {
          if (inPreview) return;
          card.show();
          ensureLoaded();
        }}
        onBlur={() => {
          if (!inPreview) card.hide();
        }}
        onClick={(e) => {
          onClick?.(e);
          if (!e.defaultPrevented) handleOpen(e);
        }}
      >
        <LayersIcon size={12} />
        <span>{children}</span>
      </a>

      {!inPreview && (
        <Popover
          anchor={anchorRef}
          open={card.open}
          onClose={card.close}
          placement="top"
          align="start"
          role="tooltip"
          className="lib-ref-pop"
        >
          <div
            className="lib-ref-pop-inner"
            onMouseEnter={card.show}
            onMouseLeave={card.hide}
          >
            {!state ? (
              <div className="lib-ref-pop-loading">
                <Spinner size={14} />
              </div>
            ) : state.error || !item ? (
              <div className="lib-ref-pop-empty">{t("lib.refNotFound")}</div>
            ) : (
              <>
                <div className="lib-ref-pop-head">
                  <div className="lib-ref-pop-title-wrap">
                    <span className="lib-ref-pop-title">{item.title}</span>
                    <span className="lib-ref-pop-meta">
                      {item.notebook_name} / {item.section_name}
                      {sectionBadge && ` · ${sectionBadge}`}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="insp-icon"
                    title={t("lib.openInLibrary")}
                    aria-label={t("lib.openInLibrary")}
                    onClick={handleOpen}
                  >
                    <ExternalLinkIcon size={13} />
                  </button>
                </div>

                <div className="lib-ref-pop-body">
                  {item.kind === "markdown" && section ? (
                    <InLibraryPreviewContext.Provider value={true}>
                      <Markdown text={section.text} />
                    </InLibraryPreviewContext.Provider>
                  ) : item.kind === "mermaid" && cachedMermaid ? (
                    <div
                      className="lib-ref-pop-svg"
                      dangerouslySetInnerHTML={{ __html: cachedMermaid }}
                    />
                  ) : (
                    <div className="lib-ref-pop-excerpt">
                      {formatLibraryExcerpt(item.kind, item.content) || item.title}
                    </div>
                  )}
                </div>
              </>
            )}
          </div>
        </Popover>
      )}
    </>
  );
}
