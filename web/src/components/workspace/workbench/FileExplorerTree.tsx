import { useCallback, useEffect, useRef, useState } from "react";
import { workspaceWorkbench, type TreeEntry, type WorkbenchRootInfo } from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";

interface FileExplorerTreeProps {
  sessionId: string;
  roots: WorkbenchRootInfo[];
  activeRoot: string;
  activePath: string | null;
  refreshKey: number;
  onSelectFile: (root: string, path: string) => void;
  onQuotePath: (root: string, path: string) => void;
  onChanged: () => void;
  onError: (msg: string) => void;
  onOpenQuickSearch?: () => void;
}

type CreateMode = { kind: "file" | "folder"; root: string; dir: string } | null;

interface ContextMenuState {
  x: number;
  y: number;
  root: string;
  readOnly: boolean;
  entry: TreeEntry | null; // null = root row
}

const BRACE_EXTS = new Set(["ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "css", "scss", "less", "yaml", "yml", "toml"]);
const CODE_EXTS = new Set(["rs", "go", "py", "c", "h", "cpp", "cc", "hpp", "java", "kt", "swift", "rb", "sh", "bash", "zsh", "sql", "html", "xml", "svg", "zig", "lua"]);

function ChevIcon({ open }: { open: boolean }) {
  return (
    <svg className="wb-tree-chev-svg" width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      {open ? (
        <path d="M4 6l4 4 4-4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      ) : (
        <path d="M6 4l4 4-4 4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      )}
    </svg>
  );
}

function RootFolderIcon() {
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

function FolderNodeIcon() {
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

function FileNodeIcon({ name }: { name: string }) {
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

function CtxIcon({ kind }: { kind: "open" | "newFile" | "newFolder" | "mention" | "copy" | "download" | "upload" | "search" | "rename" | "delete" }) {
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
    case "delete":
      return (
        <svg {...s}>
          <path d="M4 7h16M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M6 7l1 12a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1l1-12" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
  }
}

export function FileExplorerTree({
  sessionId,
  roots,
  activeRoot,
  activePath,
  refreshKey,
  onSelectFile,
  onQuotePath,
  onChanged,
  onError,
  onOpenQuickSearch,
}: FileExplorerTreeProps) {
  const t = useT();
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [children, setChildren] = useState<Record<string, TreeEntry[]>>({});
  const [loadingKeys, setLoadingKeys] = useState<Record<string, boolean>>({});
  const [createMode, setCreateMode] = useState<CreateMode>(null);
  const [createName, setCreateName] = useState("");
  const [renaming, setRenaming] = useState<{ root: string; path: string; next: string } | null>(null);
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const fileUploadRef = useRef<HTMLInputElement>(null);

  const dirKey = (root: string, path: string) => `${root}::${path}`;

  // Dismiss context menu on outside click, Escape, or scroll.
  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("scroll", close, true);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", close, true);
    };
  }, [ctxMenu]);

  const openContextMenu = (
    e: React.MouseEvent,
    root: string,
    readOnly: boolean,
    entry: TreeEntry | null,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const menuW = 236;
    const menuH = 290;
    const x = Math.min(e.clientX, window.innerWidth - menuW - 8);
    const y = Math.min(e.clientY, window.innerHeight - menuH - 8);
    setCtxMenu({ x: Math.max(8, x), y: Math.max(8, y), root, readOnly, entry });
  };

  const loadDir = useCallback(
    async (root: string, path: string) => {
      const k = dirKey(root, path);
      setLoadingKeys((prev) => ({ ...prev, [k]: true }));
      try {
        const res = await workspaceWorkbench.tree(sessionId, {
          root: root || undefined,
          path,
          includeHidden: showHidden,
          includeGit: true,
        });
        setChildren((prev) => ({ ...prev, [k]: res.entries }));
      } catch (e) {
        onError(errorText(e));
      } finally {
        setLoadingKeys((prev) => ({ ...prev, [k]: false }));
      }
    },
    [sessionId, showHidden, onError],
  );

  // Auto-expand and load root folders whenever roots, hidden toggle, or refreshKey changes.
  useEffect(() => {
    for (const r of roots) {
      const k = dirKey(r.alias, "");
      setExpanded((prev) => (k in prev ? prev : { ...prev, [k]: true }));
      void loadDir(r.alias, "");
    }
  }, [roots, showHidden, refreshKey, loadDir]);

  const toggleDir = (root: string, path: string) => {
    const k = dirKey(root, path);
    const next = !expanded[k];
    setExpanded((prev) => ({ ...prev, [k]: next }));
    if (next) void loadDir(root, path);
  };

  const targetRoot = roots.find((r) => r.alias === activeRoot) ?? roots[0];
  const currentDir = activePath && activePath.includes("/") ? activePath.slice(0, activePath.lastIndexOf("/")) : "";

  const submitCreate = async () => {
    if (!createMode) return;
    const trimmed = createName.trim().replace(/^\/+|\/+$/g, "");
    if (!trimmed) {
      setCreateMode(null);
      return;
    }
    const fullPath = createMode.dir ? `${createMode.dir}/${trimmed}` : trimmed;
    try {
      if (createMode.kind === "file") {
        await workspaceWorkbench.createFile(sessionId, {
          root: createMode.root || undefined,
          path: fullPath,
          content: "",
        });
        onSelectFile(createMode.root, fullPath);
      } else {
        await workspaceWorkbench.mkdir(sessionId, {
          root: createMode.root || undefined,
          path: fullPath,
        });
      }
      setCreateMode(null);
      setCreateName("");
      await loadDir(createMode.root, createMode.dir);
      onChanged();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const submitRename = async () => {
    if (!renaming) return;
    const next = renaming.next.trim().replace(/^\/+|\/+$/g, "");
    if (!next || next === renaming.path) {
      setRenaming(null);
      return;
    }
    try {
      await workspaceWorkbench.rename(sessionId, {
        root: renaming.root || undefined,
        from: renaming.path,
        to: next,
      });
      const parent = renaming.path.includes("/") ? renaming.path.slice(0, renaming.path.lastIndexOf("/")) : "";
      setRenaming(null);
      await loadDir(renaming.root, parent);
      onChanged();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const handleDelete = async (root: string, entry: TreeEntry) => {
    if (!window.confirm(t("wb.confirmDelete", { path: entry.path }))) return;
    try {
      await workspaceWorkbench.deleteEntry(sessionId, {
        root: root || undefined,
        path: entry.path,
        recursive: entry.is_dir,
      });
      const parent = entry.path.includes("/") ? entry.path.slice(0, entry.path.lastIndexOf("/")) : "";
      await loadDir(root, parent);
      onChanged();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const handleUpload = async (file: File) => {
    if (!targetRoot) return;
    const reader = new FileReader();
    reader.onload = async () => {
      const raw = typeof reader.result === "string" ? reader.result : "";
      const b64 = raw.includes(",") ? raw.split(",")[1] : raw;
      const destPath = currentDir ? `${currentDir}/${file.name}` : file.name;
      try {
        await workspaceWorkbench.uploadFile(sessionId, {
          root: targetRoot.alias || undefined,
          path: destPath,
          content_base64: b64,
        });
        await loadDir(targetRoot.alias, currentDir);
        onChanged();
      } catch (e) {
        onError(errorText(e));
      }
    };
    reader.readAsDataURL(file);
  };

  const needle = filter.trim().toLowerCase();

  const renderEntries = (root: string, path: string, readOnly: boolean) => {
    const k = dirKey(root, path);
    const list = children[k] ?? [];
    const filtered = needle
      ? list.filter((e) => e.is_dir || e.name.toLowerCase().includes(needle) || e.path.toLowerCase().includes(needle))
      : list;

    if (loadingKeys[k] && list.length === 0) {
      return <div className="wb-tree-empty">…</div>;
    }
    if (filtered.length === 0) {
      return <div className="wb-tree-empty">{t("wb.emptyDir")}</div>;
    }

    return filtered.map((entry) => {
      const isSelected = activeRoot === root && activePath === entry.path;
      const isCtxTarget = ctxMenu?.root === root && ctxMenu?.entry?.path === entry.path;
      const isExp = !!expanded[dirKey(root, entry.path)];
      const isRen = renaming?.root === root && renaming?.path === entry.path;

      return (
        <div key={entry.path} className="wb-tree-node">
          <div
            className={`wb-tree-row ${entry.is_dir ? "is-dir" : "is-file"} ${isSelected ? "selected" : ""} ${isCtxTarget ? "ctx-target" : ""} ${entry.ignored ? "ignored" : ""}`}
            onContextMenu={(e) => openContextMenu(e, root, readOnly, entry)}
          >
            {isRen ? (
              <input
                type="text"
                className="wb-inline-input"
                autoFocus
                value={renaming.next}
                onChange={(e) => setRenaming({ ...renaming, next: e.target.value })}
                onBlur={() => void submitRename()}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void submitRename();
                  if (e.key === "Escape") setRenaming(null);
                }}
              />
            ) : (
              <>
                <button
                  type="button"
                  className="wb-tree-btn"
                  onClick={() => (entry.is_dir ? toggleDir(root, entry.path) : onSelectFile(root, entry.path))}
                  title={entry.path}
                >
                  {entry.is_dir && (
                    <span className="wb-tree-chev">
                      <ChevIcon open={isExp} />
                    </span>
                  )}
                  {entry.is_dir ? <FolderNodeIcon /> : <FileNodeIcon name={entry.name} />}
                  <span className={`wb-tree-name ${!entry.is_dir || entry.ignored ? "mono" : ""}`}>
                    {entry.name}
                  </span>
                </button>
                <div className="wb-tree-meta">
                  {entry.ignored && <span className="wb-git-badge ign">ign</span>}
                  {!entry.ignored && entry.git_status && (
                    <span className={`wb-git-badge st-${entry.git_status.toLowerCase()}`}>{entry.git_status}</span>
                  )}
                </div>
              </>
            )}
          </div>
          {entry.is_dir && isExp && (
            <div className="wb-tree-children">{renderEntries(root, entry.path, readOnly)}</div>
          )}
        </div>
      );
    });
  };

  const ctxTargetDir = ctxMenu
    ? ctxMenu.entry
      ? ctxMenu.entry.is_dir
        ? ctxMenu.entry.path
        : ctxMenu.entry.path.includes("/")
          ? ctxMenu.entry.path.slice(0, ctxMenu.entry.path.lastIndexOf("/"))
          : ""
      : ""
    : "";

  return (
    <div className="wb-explorer">
      <div className="wb-explorer-top">
        <div className="wb-search-box">
          <span className="wb-search-ico"><CtxIcon kind="search" /></span>
          <input
            type="text"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={t("wb.filterFiles")}
            aria-label={t("wb.filterFiles")}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k" && onOpenQuickSearch) {
                e.preventDefault();
                onOpenQuickSearch();
              }
            }}
          />
        </div>
        <div className="wb-explorer-toolbar">
          <div className="wb-explorer-btns">
            {targetRoot && !targetRoot.read_only && (
              <>
                <button
                  type="button"
                  className="wb-icon-btn"
                  title={t("wb.newFile")}
                  onClick={() => {
                    setCreateMode({ kind: "file", root: targetRoot.alias, dir: currentDir });
                    setCreateName("");
                  }}
                >
                  <CtxIcon kind="newFile" />
                </button>
                <button
                  type="button"
                  className="wb-icon-btn"
                  title={t("wb.newFolder")}
                  onClick={() => {
                    setCreateMode({ kind: "folder", root: targetRoot.alias, dir: currentDir });
                    setCreateName("");
                  }}
                >
                  <CtxIcon kind="newFolder" />
                </button>
                <button
                  type="button"
                  className="wb-icon-btn"
                  title={t("wb.upload")}
                  onClick={() => fileUploadRef.current?.click()}
                >
                  <CtxIcon kind="upload" />
                </button>
                <input
                  ref={fileUploadRef}
                  type="file"
                  style={{ display: "none" }}
                  onChange={(e) => {
                    const f = e.target.files?.[0];
                    if (f) void handleUpload(f);
                    e.target.value = "";
                  }}
                />
              </>
            )}
            {activePath && (
              <a
                className="wb-icon-btn"
                title={t("wb.download")}
                href={workspaceWorkbench.downloadUrl(sessionId, activePath, activeRoot || undefined)}
                download
              >
                <CtxIcon kind="download" />
              </a>
            )}
          </div>
          <button
            type="button"
            className="wb-chip-btn mono"
            onClick={() => setShowHidden((v) => !v)}
          >
            {showHidden ? t("wb.showHidden") : t("wb.hideHidden")}
          </button>
        </div>
        {createMode && (
          <div className="wb-create-bar">
            <input
              type="text"
              className="wb-inline-input"
              autoFocus
              placeholder={createMode.kind === "file" ? "path/to/file.rs" : "folder-name"}
              value={createName}
              onChange={(e) => setCreateName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void submitCreate();
                if (e.key === "Escape") setCreateMode(null);
              }}
              onBlur={() => void submitCreate()}
            />
          </div>
        )}
      </div>

      <div className="wb-tree-scroll">
        {roots.map((r) => {
          const rk = dirKey(r.alias, "");
          const isExp = expanded[rk] ?? true;
          const isRootCtx = ctxMenu?.root === r.alias && ctxMenu?.entry === null;
          return (
            <div key={r.alias || r.path} className="wb-root-group">
              <button
                type="button"
                className={`wb-root-row ${isRootCtx ? "ctx-target" : ""}`}
                onClick={() => toggleDir(r.alias, "")}
                onContextMenu={(e) => openContextMenu(e, r.alias, r.read_only, null)}
              >
                <span className="wb-tree-chev">
                  <ChevIcon open={isExp} />
                </span>
                <RootFolderIcon />
                <span className="wb-root-label">{r.label}</span>
                {r.ssh_host && <span className="wb-root-tag mono">SSH</span>}
                {r.read_only && <span className="wb-root-tag">{t("wb.readOnly")}</span>}
              </button>
              {isExp && <div className="wb-tree-children">{renderEntries(r.alias, "", r.read_only)}</div>}
            </div>
          );
        })}
      </div>

      {ctxMenu && (
        <div
          className="wb-ctx-menu"
          role="menu"
          style={{ top: ctxMenu.y, left: ctxMenu.x }}
          onPointerDown={(e) => e.stopPropagation()}
        >
          {ctxMenu.entry && !ctxMenu.entry.is_dir && (
            <button
              type="button"
              role="menuitem"
              className="wb-ctx-item"
              onClick={() => {
                onSelectFile(ctxMenu.root, ctxMenu.entry!.path);
                setCtxMenu(null);
              }}
            >
              <span className="wb-ctx-ico"><CtxIcon kind="open" /></span>
              <span className="wb-ctx-label">{t("wb.openInEditor")}</span>
              <span className="wb-ctx-kbd">↵</span>
            </button>
          )}
          {!ctxMenu.readOnly && (
            <>
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  setCreateMode({ kind: "file", root: ctxMenu.root, dir: ctxTargetDir });
                  setCreateName("");
                  setCtxMenu(null);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="newFile" /></span>
                <span className="wb-ctx-label">{t("wb.newFile")}…</span>
              </button>
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  setCreateMode({ kind: "folder", root: ctxMenu.root, dir: ctxTargetDir });
                  setCreateName("");
                  setCtxMenu(null);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="newFolder" /></span>
                <span className="wb-ctx-label">{t("wb.newFolder")}…</span>
              </button>
            </>
          )}
          {ctxMenu.entry && (
            <>
              <div className="wb-ctx-sep" />
              {!ctxMenu.entry.is_dir && (
                <button
                  type="button"
                  role="menuitem"
                  className="wb-ctx-item"
                  onClick={() => {
                    onQuotePath(ctxMenu.root, ctxMenu.entry!.path);
                    setCtxMenu(null);
                  }}
                >
                  <span className="wb-ctx-ico accent"><CtxIcon kind="mention" /></span>
                  <span className="wb-ctx-label">{t("wb.mentionInChat")}</span>
                  <span className="wb-ctx-kbd">@</span>
                </button>
              )}
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  const rel = ctxMenu.root ? `${ctxMenu.root}/${ctxMenu.entry!.path}` : ctxMenu.entry!.path;
                  void navigator.clipboard?.writeText(rel);
                  setCtxMenu(null);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="copy" /></span>
                <span className="wb-ctx-label">{t("wb.copyRelPath")}</span>
                <span className="wb-ctx-kbd">⌘⇧C</span>
              </button>
              {!ctxMenu.entry.is_dir && (
                <a
                  role="menuitem"
                  className="wb-ctx-item"
                  href={workspaceWorkbench.downloadUrl(sessionId, ctxMenu.entry.path, ctxMenu.root || undefined)}
                  download
                  onClick={() => setCtxMenu(null)}
                >
                  <span className="wb-ctx-ico"><CtxIcon kind="download" /></span>
                  <span className="wb-ctx-label">{t("wb.download")}</span>
                </a>
              )}
            </>
          )}
          {ctxMenu.entry && !ctxMenu.readOnly && (
            <>
              <div className="wb-ctx-sep" />
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  setRenaming({ root: ctxMenu.root, path: ctxMenu.entry!.path, next: ctxMenu.entry!.path });
                  setCtxMenu(null);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="rename" /></span>
                <span className="wb-ctx-label">{t("wb.rename")}</span>
                <span className="wb-ctx-kbd">F2</span>
              </button>
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item is-danger"
                onClick={() => {
                  const target = ctxMenu.entry!;
                  const r = ctxMenu.root;
                  setCtxMenu(null);
                  void handleDelete(r, target);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="delete" /></span>
                <span className="wb-ctx-label">{t("wb.delete")}</span>
                <span className="wb-ctx-kbd">Del</span>
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
}
