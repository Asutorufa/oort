import { createContext, memo, useContext, useEffect, useMemo, useRef, useState, type ComponentProps, type MouseEvent } from "react";
import ReactMarkdown from "react-markdown";
import rehypeKatex from "rehype-katex";
import remarkMath from "remark-math";
import "katex/dist/katex.min.css";
import remarkGfm from "remark-gfm";
import { copyText } from "../common";
import { prepareMath } from "./mathPrep";
import { MermaidBlock } from "./MermaidBlock";
import { Lightbox, useLightboxGallery } from "./Lightbox";
import { useT } from "../../i18n";
import { attachmentBaseUrl, imageName, inlineAttachmentHref, isAttachmentHref } from "../../lib/markdownImages";
import { useOpenInCanvas } from "../canvas/context";
import type { CanvasKind } from "../canvas/model";
import { renderHast, useHighlighter } from "../workspace/workbench/highlighter";

const StreamingCtx = createContext<{ streaming: boolean; unclosedMermaidCode: string | null }>({
  streaming: false,
  unclosedMermaidCode: null,
});

/** Detects if the markdown ends with an unclosed ```mermaid fenced code block while streaming. */
function findUnclosedMermaid(src: string): string | null {
  const lines = src.split("\n");
  let openLang: string | null = null;
  let buf: string[] = [];
  for (const line of lines) {
    const trimmed = line.trimStart();
    if (openLang === null) {
      const m = /^```([a-zA-Z0-9_-]*)/.exec(trimmed);
      if (m) {
        openLang = m[1].toLowerCase();
        buf = [];
      }
    } else if (/^```\s*$/.test(trimmed)) {
      openLang = null;
      buf = [];
    } else {
      buf.push(line);
    }
  }
  return openLang === "mermaid" ? buf.join("\n").replace(/\n$/, "") : null;
}

interface HastNode {
  type: string;
  value?: string;
  tagName?: string;
  properties?: { className?: unknown };
  children?: HastNode[];
}

const hastText = (n: HastNode | undefined): string =>
  !n ? "" : n.type === "text" ? (n.value ?? "") : (n.children ?? []).map(hastText).join("");

/** Prose-like fence languages wrap naturally instead of spawning a horizontal scroll layer. */
const WRAP_CODE_LANGS = new Set(["markdown", "md", "text", "txt", "plaintext", "plain"]);
const CANVAS_CODE_LANGS: Record<string, CanvasKind> = { html: "html", htm: "html", svg: "svg" };

/** `<pre>` with the language and a copy button (the raw text comes from the source AST). */
function CodeBlock({ node, children, ...rest }: ComponentProps<"pre"> & { node?: HastNode }) {
  const [copied, setCopied] = useState(false);
  const t = useT();
  const openInCanvas = useOpenInCanvas();
  const { streaming, unclosedMermaidCode } = useContext(StreamingCtx);
  const code = node?.children?.find((c) => c.tagName === "code");
  const lang = ((code?.properties?.className as string[] | undefined) ?? [])
    .find((c) => c.startsWith("language-"))
    ?.slice("language-".length);
  const text = hastText(code).replace(/\n$/, "");
  const lowerLang = lang?.toLowerCase() ?? null;
  const isMermaid = lowerLang === "mermaid";
  const highlightLang = lowerLang && !isMermaid ? lowerLang : null;
  const highlighter = useHighlighter(highlightLang);
  const highlighted = useMemo(
    () => (highlighter && highlightLang ? highlighter(text, highlightLang) : null),
    [highlighter, highlightLang, text],
  );
  if (isMermaid) {
    const isUnclosed = streaming && unclosedMermaidCode !== null && text === unclosedMermaidCode;
    return <MermaidBlock code={text} streaming={isUnclosed} />;
  }
  // Short untagged output ("Wrote a.txt (+1 -1).", a one-word answer) is a result line, not
  // source code: no language label, no copy bar, no highlighting.
  if (!lang && text.split("\n").length <= 3 && text.length <= 240) {
    return <div className="result-line">{text}</div>;
  }
  const wrap = !!lowerLang && WRAP_CODE_LANGS.has(lowerLang);
  const canvasKind = lowerLang ? CANVAS_CODE_LANGS[lowerLang] : undefined;
  return (
    <div className={wrap ? "code-block wrap" : "code-block"}>
      <div className="code-head">
        <span>{lang ?? ""}</span>
        <div className="code-head-actions">
          {openInCanvas && canvasKind && !streaming && (
            <button
              type="button"
              className="text-btn"
              title={t("canvas.openHint")}
              onClick={() => openInCanvas({ kind: canvasKind, content: text })}
            >
              {t("canvas.open")}
            </button>
          )}
          <button
            className="text-btn"
            onClick={async () => {
              await copyText(text);
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1200);
            }}
          >
            {copied ? t("common.copied") : t("common.copy")}
          </button>
        </div>
      </div>
      <pre {...rest}>
        {highlighted ? (
          <code className={lang ? `hljs language-${lang}` : "hljs"}>{highlighted.map(renderHast)}</code>
        ) : (
          children
        )}
      </pre>
    </div>
  );
}

const InLink = createContext(false);

/** A click shows it large, with the other images of the chat if it is one of them. In a link it follows the link. */
function MarkdownImage({ node: _node, src, alt = "", ...rest }: ComponentProps<"img"> & { node?: HastNode }) {
  const t = useT();
  const openInGallery = useLightboxGallery();
  const [open, setOpen] = useState<number | null>(null);
  const linked = useContext(InLink);
  const image = <img {...rest} src={src} alt={alt} />;
  if (linked || !src) return image;
  const filename = imageName({ url: src, alt });
  return (
    <>
      <button
        type="button"
        className="md-image"
        aria-label={t("image.open", { name: filename ?? t("image.alt") })}
        onClick={() => {
          if (!openInGallery?.(src)) setOpen(0);
        }}
      >
        {image}
      </button>
      <Lightbox images={[{ url: src, filename }]} index={open} onIndex={setOpen} />
    </>
  );
}

/**
 * Links to Oort attachments open inline (`?inline=1`) in a new tab on middle/modifier click, and
 * preview image attachments in the Lightbox on normal click (falling back to opening inline if
 * the attachment is not an image).
 */
function MarkdownLink({ node, href, children, onClick, ...rest }: ComponentProps<"a"> & { node?: HastNode }) {
  const openInGallery = useLightboxGallery();
  const [open, setOpen] = useState<number | null>(null);
  const probeRef = useRef<HTMLImageElement | null>(null);
  const isAttachment = isAttachmentHref(href);
  const resolvedHref = isAttachment ? inlineAttachmentHref(href) : href;
  const rawUrl = isAttachment ? attachmentBaseUrl(href) : undefined;
  const label = useMemo(() => (isAttachment ? hastText(node).trim() || undefined : undefined), [isAttachment, node]);

  useEffect(() => {
    return () => {
      if (probeRef.current) {
        probeRef.current.onload = null;
        probeRef.current.onerror = null;
        probeRef.current = null;
      }
    };
  }, []);

  if (!isAttachment || !resolvedHref || !rawUrl) {
    return (
      <a {...rest} href={href} onClick={onClick} target="_blank" rel="noreferrer noopener">
        <InLink.Provider value={true}>{children}</InLink.Provider>
      </a>
    );
  }

  const handleClick = (e: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(e);
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) {
      return;
    }
    e.preventDefault();
    if (openInGallery?.(rawUrl)) return;
    if (probeRef.current) {
      probeRef.current.onload = null;
      probeRef.current.onerror = null;
    }
    const probe = new Image();
    probeRef.current = probe;
    probe.onload = () => {
      if (probeRef.current !== probe) return;
      probeRef.current = null;
      setOpen(0);
    };
    probe.onerror = () => {
      if (probeRef.current !== probe) return;
      probeRef.current = null;
      window.open(resolvedHref, "_blank", "noopener,noreferrer");
    };
    probe.src = rawUrl;
  };

  return (
    <>
      <a {...rest} href={resolvedHref} onClick={handleClick} target="_blank" rel="noreferrer noopener">
        <InLink.Provider value={true}>{children}</InLink.Provider>
      </a>
      <Lightbox
        images={[{ url: rawUrl, filename: label ?? imageName({ url: rawUrl, alt: "" }) }]}
        index={open}
        onIndex={setOpen}
      />
    </>
  );
}

const components = {
  pre: CodeBlock,
  img: MarkdownImage,
  a: MarkdownLink,
  table: ({ children, ...rest }: ComponentProps<"table">) => (
    <div className="md-table-wrap">
      <table {...rest}>{children}</table>
    </div>
  ),
};

const REMARK_PLUGINS: ComponentProps<typeof ReactMarkdown>["remarkPlugins"] = [
  remarkGfm,
  [remarkMath, { singleDollarTextMath: false }],
];

const REHYPE_PLUGINS: ComponentProps<typeof ReactMarkdown>["rehypePlugins"] = [
  [rehypeKatex, { throwOnError: false, strict: "ignore", errorColor: "var(--text-secondary)" }],
];

/** GitHub-flavored Markdown with math (KaTeX), Mermaid diagrams, and lazy lowlight code blocks. */
export default memo(function Markdown({ text, streaming = false }: { text: string; streaming?: boolean }) {
  const unclosedMermaidCode = streaming ? findUnclosedMermaid(text) : null;
  const ctxValue = useMemo(() => ({ streaming, unclosedMermaidCode }), [streaming, unclosedMermaidCode]);
  return (
    <StreamingCtx.Provider value={ctxValue}>
      <div className="markdown">
        <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={components}>
          {prepareMath(text)}
        </ReactMarkdown>
      </div>
    </StreamingCtx.Provider>
  );
});
