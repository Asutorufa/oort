import { motion, useReducedMotion } from "motion/react";
import { snappy } from "../../../lib/motion";

/** Stitch #166 explorer icons (tree nodes, toolbar, and context menu). */

const BRACE_EXTS = new Set(["ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "css", "scss", "less", "yaml", "yml", "toml"]);
const CODE_EXTS = new Set(["rs", "go", "py", "c", "h", "cpp", "cc", "hpp", "java", "kt", "swift", "rb", "sh", "bash", "zsh", "sql", "html", "xml", "svg", "zig", "lua"]);

export function ChevIcon({ open }: { open: boolean }) {
  const reduced = useReducedMotion();
  return (
    <motion.svg
      className="wb-tree-chev-svg"
      width="12"
      height="12"
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      initial={false}
      animate={{ rotate: open ? 90 : 0 }}
      transition={reduced ? { duration: 0 } : snappy}
    >
      <path d="M6 4l4 4-4 4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
    </motion.svg>
  );
}

export function RootFolderIcon() {
  return (
    <svg className="wb-tree-icon root" width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <path
        d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.38a1.5 1.5 0 0 1 1.06.44l1.12 1.12a1.5 1.5 0 0 0 1.06.44H19.5A1.5 1.5 0 0 1 21 8.5v9A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5v-11Z"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinejoin="round"
      />
      <path
        d="M12 10.2l.82 1.66 1.83.27-1.32 1.29.31 1.83L12 14.38l-1.64.87.31-1.83-1.32-1.29 1.83-.27L12 10.2Z"
        fill="currentColor"
      />
    </svg>
  );
}

export function FolderNodeIcon({ open = false }: { open?: boolean }) {
  if (open) {
    return (
      <svg className="wb-tree-icon dir" width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
        <path
          d="M3.5 17V7a2 2 0 0 1 2-2h4l2 2.5h6a2 2 0 0 1 2 2V11"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path
          d="m3.5 17 2.3-5a2 2 0 0 1 1.8-1h12.1a1.2 1.2 0 0 1 1.1 1.7l-2.2 5a2 2 0 0 1-1.8 1.3h-11.3a2 2 0 0 1-2-2Z"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  return (
    <svg className="wb-tree-icon dir" width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <path
        d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.38a1.5 1.5 0 0 1 1.06.44l1.12 1.12a1.5 1.5 0 0 0 1.06.44H19.5A1.5 1.5 0 0 1 21 8.5v9A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5v-11Z"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function FileNodeIcon({ name }: { name: string }) {
  const ext = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1).toLowerCase() : "";
  if (BRACE_EXTS.has(ext)) {
    return (
      <svg className="wb-tree-icon file-brace" width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
        <path
          d="M9 5c-1.5 0-2 .8-2 2v3c0 1-.8 2-2 2 1.2 0 2 1 2 2v3c0 1.2.5 2 2 2M15 5c1.5 0 2 .8 2 2v3c0 1 .8 2 2 2-1.2 0-2 1-2 2v3c0 1.2-.5 2-2 2"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (CODE_EXTS.has(ext)) {
    return (
      <svg className="wb-tree-icon file-code" width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
        <path
          d="M8.5 8L4.5 12l4 4M15.5 8l4 4-4 4"
          stroke="currentColor"
          strokeWidth="1.9"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  return (
    <svg className="wb-tree-icon file-doc" width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <path
        d="M6.5 4h7.5L18.5 8.5V19a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1Z"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinejoin="round"
      />
      <path d="M14 4v4.5h4.5" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
    </svg>
  );
}

export function CtxIcon({ kind }: { kind: "open" | "newFile" | "newFolder" | "mention" | "copy" | "download" | "upload" | "search" | "rename" | "delete" | "panelClose" | "panelOpen" | "eyeOff" | "eye" | "collapseAll" }) {
  const s = { width: 15, height: 15, viewBox: "0 0 24 24", fill: "none", "aria-hidden": true as const };
  switch (kind) {
    case "open":
      return (
        <svg {...s}>
          <path d="M14 4h6v6M10 14L20 4M19 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h5" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "newFile":
      return (
        <svg {...s}>
          <path d="M6.5 4h7.5L18.5 8.5V19a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1Z" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />
          <path d="M12 11v5M9.5 13.5h5" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      );
    case "newFolder":
      return (
        <svg {...s}>
          <path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.38l2.18 2h8.44A1.5 1.5 0 0 1 21 8.5v9A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5v-11Z" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />
          <path d="M12 10.5v5M9.5 13h5" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      );
    case "mention":
      return (
        <svg {...s}>
          <circle cx="12" cy="12" r="3.5" stroke="currentColor" strokeWidth="1.7" />
          <path d="M15.5 12v1a2 2 0 1 0 4 0v-1a7.5 7.5 0 1 0-3 6" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      );
    case "copy":
      return (
        <svg {...s}>
          <rect x="9" y="9" width="11" height="11" rx="2" stroke="currentColor" strokeWidth="1.7" />
          <path d="M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      );
    case "search":
      return (
        <svg {...s}>
          <circle cx="11" cy="11" r="6.5" stroke="currentColor" strokeWidth="1.7" />
          <path d="M16 16l4 4" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      );
    case "upload":
      return (
        <svg {...s}>
          <path d="M12 15V4m0 0l-4 4m4-4l4 4M5 19h14" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "download":
      return (
        <svg {...s}>
          <path d="M12 4v11m0 0l-4-4m4 4l4-4M5 19h14" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "rename":
      return (
        <svg {...s}>
          <path d="M4 20h16M14.5 5.5l4 4L9 19H5v-4l9.5-9.5Z" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "panelClose":
    case "panelOpen":
      return (
        <svg {...s}>
          <rect x="3.5" y="4.5" width="17" height="15" rx="2" stroke="currentColor" strokeWidth="1.7" />
          <path d="M9 4.5v15" stroke="currentColor" strokeWidth="1.7" />
          <path
            d={kind === "panelClose" ? "M15.5 10l-2 2 2 2" : "M13.5 10l2 2-2 2"}
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "eye":
      return (
        <svg {...s}>
          <path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round" />
          <circle cx="12" cy="12" r="3" stroke="currentColor" strokeWidth="1.7" />
        </svg>
      );
    case "eyeOff":
      return (
        <svg {...s}>
          <path d="M10.6 5.6A9.7 9.7 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-2.6 3.4M6.6 6.9C3.9 8.6 2.5 12 2.5 12S6 18.5 12 18.5c1.8 0 3.3-.5 4.6-1.3" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M9.9 9.9a3 3 0 0 0 4.2 4.2M4 4l16 16" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      );
    case "collapseAll":
      return (
        <svg {...s}>
          <path d="M8 4l4 4 4-4M8 20l4-4 4 4" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "delete":
      return (
        <svg {...s}>
          <path d="M4 7h16M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M6 7l1 12a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1l1-12" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
  }
}
