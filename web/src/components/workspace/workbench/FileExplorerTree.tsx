import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { workspaceWorkbench, type TreeEntry, type WorkbenchRootInfo } from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { MoreIcon, RefreshIcon, Spinner } from "../../../brand/Icons";
import { collapse, instantCollapse, popover } from "../../../lib/motion";
import { COMMAND_PALETTE_SHORTCUT } from "../../../lib/shortcuts";
import { ChevIcon, CtxIcon, FileNodeIcon, FolderNodeIcon } from "./treeIcons";
import {
  canDropInto,
  joinDir,
  parentDirOf,
  uniqueCopyName,
  type DragEntry,
  type ExplorerClipboard,
} from "./explorerUtils";
import { loadExpandedDirs, loadShowHidden, saveExpandedDirs, saveShowHidden } from "./workbenchPrefs";

interface FileExplorerTreeProps {
  sessionId: string;
  roots: WorkbenchRootInfo[];
  activeRoot: string;
  worktreeId?: string;
  forceReadOnly?: boolean;
  activePath: string | null;
  refreshKey: number;
  onSelectFile: (root: string, path: string) => void;
  onQuotePath: (root: string, path: string) => void;
  onChanged: () => void;
  onError: (msg: string) => void;
  onOpenQuickSearch?: () => void;
  /** When set, shows the Stitch "collapse file list" button next to the filter box. */
  onCollapse?: () => void;
}

type CreateMode = { kind: "file" | "folder"; root: string; dir: string } | null;

interface ContextMenuState {
  x: number;
  y: number;
  root: string;
  readOnly: boolean;
  entry: TreeEntry | null; // null = root row
}

export function FileExplorerTree({
  sessionId,
  roots,
  activeRoot,
  worktreeId,
  forceReadOnly = false,
  activePath,
  refreshKey,
  onSelectFile,
  onQuotePath,
  onChanged,
  onError,
  onOpenQuickSearch,
  onCollapse,
}: FileExplorerTreeProps) {
  const t = useT();
  const reduced = useReducedMotion();
  const treeCollapse = reduced ? instantCollapse : collapse;
  const menuVariants = popover("top");
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(loadShowHidden);
  useEffect(() => saveShowHidden(showHidden), [showHidden]);
  // Open folders are remembered per session, so the tree comes back as it was left.
  const [expanded, setExpanded] = useState<Record<string, boolean>>(() => loadExpandedDirs(sessionId));
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;
  const restoredFor = useRef(sessionId);
  useEffect(() => {
    if (restoredFor.current === sessionId) return;
    restoredFor.current = sessionId;
    setExpanded(loadExpandedDirs(sessionId));
    setChildren({});
  }, [sessionId]);
  useEffect(() => {
    if (restoredFor.current === sessionId) saveExpandedDirs(sessionId, expanded);
  }, [sessionId, expanded]);
  const [children, setChildren] = useState<Record<string, TreeEntry[]>>({});
  const [loadingKeys, setLoadingKeys] = useState<Record<string, boolean>>({});
  const [createMode, setCreateMode] = useState<CreateMode>(null);
  const [createName, setCreateName] = useState("");
  const [renaming, setRenaming] = useState<{ root: string; path: string; next: string } | null>(null);
  const [dragItem, setDragItem] = useState<DragEntry | null>(null);
  const [dropTarget, setDropTarget] = useState<{ root: string; dir: string } | null>(null);
  const [clipboard, setClipboard] = useState<ExplorerClipboard | null>(null);
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const ctxMenuRef = useRef<HTMLDivElement>(null);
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

  // Clamp the context menu to the real viewport bounds with comfortable edge breathing room.
  useLayoutEffect(() => {
    if (!ctxMenu || !ctxMenuRef.current) return;
    const rect = ctxMenuRef.current.getBoundingClientRect();
    const edgeX = 12;
    const edgeY = 16;
    const maxX = Math.max(edgeX, window.innerWidth - rect.width - edgeX);
    const maxY = Math.max(edgeY, window.innerHeight - rect.height - edgeY);
    const clampedX = Math.max(edgeX, Math.min(ctxMenu.x, maxX));
    const clampedY = Math.max(edgeY, Math.min(ctxMenu.y, maxY));
    if (clampedX !== ctxMenu.x || clampedY !== ctxMenu.y) {
      setCtxMenu((prev) => (prev ? { ...prev, x: clampedX, y: clampedY } : prev));
    }
  }, [ctxMenu]);

  const openContextMenu = (
    e: React.MouseEvent,
    root: string,
    readOnly: boolean,
    entry: TreeEntry | null,
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const rowRect = (e.currentTarget as HTMLElement | null)?.closest(".wb-tree-row, .wb-root-row")?.getBoundingClientRect();
    const rawX = e.type === "click" && rowRect ? rowRect.left + 8 : e.clientX;
    const rawY = rowRect ? rowRect.bottom + 2 : e.clientY + 2;
    setCtxMenu({ x: Math.max(8, rawX), y: Math.max(8, rawY), root, readOnly, entry });
  };

  const wtForRoot = useCallback(
    (root: string) => (root === activeRoot ? worktreeId : undefined),
    [activeRoot, worktreeId],
  );

  useEffect(() => {
    setChildren({});
  }, [worktreeId]);

  const loadDir = useCallback(
    /** `quiet`: a remembered folder that may be gone; on failure it is forgotten, not reported. */
    async (root: string, path: string, opts?: { quiet?: boolean; expandOnLoad?: boolean }) => {
      const k = dirKey(root, path);
      setLoadingKeys((prev) => ({ ...prev, [k]: true }));
      try {
        const res = await workspaceWorkbench.tree(sessionId, {
          root: root || undefined,
          worktree: wtForRoot(root),
          path,
          includeHidden: showHidden,
          includeGit: true,
        });
        setChildren((prev) => ({ ...prev, [k]: res.entries }));
        if (opts?.expandOnLoad) {
          setExpanded((prev) => ({ ...prev, [k]: true }));
        }
      } catch (e) {
        if (opts?.quiet) {
          setExpanded((prev) => {
            const next = { ...prev };
            delete next[k];
            return next;
          });
        } else {
          onError(errorText(e));
        }
      } finally {
        setLoadingKeys((prev) => ({ ...prev, [k]: false }));
      }
    },
    [sessionId, showHidden, wtForRoot, onError],
  );

  // Auto-expand and load root folders, and reload every open sub-folder (including ones
  // restored from a previous visit), whenever roots, the hidden toggle, or refreshKey change.
  useEffect(() => {
    const open = expandedRef.current;
    for (const r of roots) {
      const k = dirKey(r.alias, "");
      setExpanded((prev) => (k in prev ? prev : { ...prev, [k]: true }));
      void loadDir(r.alias, "");
      const prefix = `${r.alias}::`;
      for (const [key, isOpen] of Object.entries(open)) {
        if (isOpen && key.startsWith(prefix) && key.length > prefix.length) {
          void loadDir(r.alias, key.slice(prefix.length), { quiet: true });
        }
      }
    }
  }, [roots, showHidden, refreshKey, loadDir]);

  const toggleDir = (root: string, path: string) => {
    const k = dirKey(root, path);
    if (expanded[k]) {
      setExpanded((prev) => ({ ...prev, [k]: false }));
      return;
    }
    if (k in children) {
      setExpanded((prev) => ({ ...prev, [k]: true }));
      void loadDir(root, path);
    } else if (!loadingKeys[k]) {
      void loadDir(root, path, { expandOnLoad: true });
    }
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
          worktree: wtForRoot(createMode.root),
          path: fullPath,
          content: "",
        });
        onSelectFile(createMode.root, fullPath);
      } else {
        await workspaceWorkbench.mkdir(sessionId, {
          root: createMode.root || undefined,
          worktree: wtForRoot(createMode.root),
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
        worktree: wtForRoot(renaming.root),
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

  const handleMoveEntry = async (item: DragEntry, targetDir: string) => {
    const destPath = joinDir(targetDir, item.name);
    if (destPath === item.path) return;
    try {
      await workspaceWorkbench.rename(sessionId, {
        root: item.root || undefined,
        worktree: wtForRoot(item.root),
        from: item.path,
        to: destPath,
      });
      const oldParent = parentDirOf(item.path);
      await Promise.all([
        loadDir(item.root, oldParent),
        loadDir(item.root, targetDir, { expandOnLoad: true }),
      ]);
      onChanged();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const handleCopyInto = async (item: DragEntry, targetDir: string) => {
    const k = dirKey(item.root, targetDir);
    let existing = children[k];
    if (!existing) {
      try {
        const res = await workspaceWorkbench.tree(sessionId, {
          root: item.root || undefined,
          worktree: wtForRoot(item.root),
          path: targetDir,
          includeHidden: showHidden,
          includeGit: false,
        });
        existing = res.entries;
      } catch {
        existing = [];
      }
    }
    const existingNames = new Set(existing.map((e) => e.name));
    const destName = uniqueCopyName(item.name, item.isDir, existingNames);
    const destPath = joinDir(targetDir, destName);
    try {
      await workspaceWorkbench.copy(sessionId, {
        root: item.root || undefined,
        worktree: wtForRoot(item.root),
        from: item.path,
        to: destPath,
      });
      await loadDir(item.root, targetDir, { expandOnLoad: true });
      onChanged();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const handlePaste = async (targetRootAlias: string, targetDir: string) => {
    if (!clipboard || clipboard.root !== targetRootAlias) return;
    const item = clipboard;
    if (item.mode === "cut") {
      if (item.isDir && (targetDir === item.path || targetDir.startsWith(`${item.path}/`))) return;
      setClipboard(null);
      await handleMoveEntry(item, targetDir);
    } else {
      await handleCopyInto(item, targetDir);
    }
  };

  const handleDelete = async (root: string, entry: TreeEntry) => {
    if (!window.confirm(t("wb.confirmDelete", { path: entry.path }))) return;
    try {
      await workspaceWorkbench.deleteEntry(sessionId, {
        root: root || undefined,
        worktree: wtForRoot(root),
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
          worktree: wtForRoot(targetRoot.alias),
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

    if (filtered.length === 0) {
      return <div className="wb-tree-empty">{t("wb.emptyDir")}</div>;
    }

    return filtered.map((entry) => {
      const isSelected = activeRoot === root && activePath === entry.path;
      const isCtxTarget = ctxMenu?.root === root && ctxMenu?.entry?.path === entry.path;
      const entryKey = dirKey(root, entry.path);
      const isLoaded = entryKey in children;
      const isInitialLoading = !!loadingKeys[entryKey] && !isLoaded;
      const isExp = !!expanded[entryKey] && isLoaded;
      const isRen = renaming?.root === root && renaming?.path === entry.path;
      const rowTargetDir = entry.is_dir ? entry.path : parentDirOf(entry.path);
      const isDragging = dragItem?.root === root && dragItem?.path === entry.path;
      const isCut = clipboard?.mode === "cut" && clipboard.root === root && clipboard.path === entry.path;
      const isDropHere = entry.is_dir && dropTarget?.root === root && dropTarget?.dir === entry.path;

      return (
        <div key={entry.path} className="wb-tree-node">
          <div
            draggable={!readOnly && !isRen}
            className={`wb-tree-row ${entry.is_dir ? "is-dir" : "is-file"} ${isSelected ? "selected" : ""} ${isCtxTarget ? "ctx-target" : ""} ${entry.ignored ? "ignored" : ""} ${isDragging ? "is-dragging" : ""} ${isCut ? "is-cut" : ""} ${isDropHere ? "drop-target" : ""}`}
            onContextMenu={(e) => openContextMenu(e, root, readOnly, entry)}
            onDragStart={(e) => {
              if (readOnly || isRen) return;
              e.stopPropagation();
              e.dataTransfer.effectAllowed = "move";
              e.dataTransfer.setData("text/plain", entry.path);
              setDragItem({ root, path: entry.path, name: entry.name, isDir: entry.is_dir });
            }}
            onDragEnd={() => {
              setDragItem(null);
              setDropTarget(null);
            }}
            onDragOver={(e) => {
              if (!canDropInto(dragItem, root, rowTargetDir, readOnly)) return;
              e.preventDefault();
              e.stopPropagation();
              e.dataTransfer.dropEffect = "move";
              if (dropTarget?.root !== root || dropTarget?.dir !== rowTargetDir) {
                setDropTarget({ root, dir: rowTargetDir });
              }
            }}
            onDragLeave={(e) => {
              if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
              if (dropTarget?.root === root && dropTarget?.dir === rowTargetDir) {
                setDropTarget(null);
              }
            }}
            onDrop={(e) => {
              if (!dragItem || !canDropInto(dragItem, root, rowTargetDir, readOnly)) return;
              e.preventDefault();
              e.stopPropagation();
              const item = dragItem;
              setDragItem(null);
              setDropTarget(null);
              void handleMoveEntry(item, rowTargetDir);
            }}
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
                      {isInitialLoading ? <Spinner size={12} /> : <ChevIcon open={isExp} />}
                    </span>
                  )}
                  {entry.is_dir ? <FolderNodeIcon open={isExp} /> : <FileNodeIcon name={entry.name} />}
                  <span className={`wb-tree-name ${!entry.is_dir || entry.ignored ? "mono" : ""}`}>
                    {entry.name}
                  </span>
                </button>
                <div className="wb-tree-meta">
                  {entry.ignored && <span className="wb-git-badge ign">ign</span>}
                  {!entry.ignored && entry.git_status && (
                    <span className={`wb-git-badge st-${entry.git_status.toLowerCase()}`}>{entry.git_status}</span>
                  )}
                  {!entry.is_dir && (
                    <button
                      type="button"
                      className="wb-tree-more"
                      aria-label={t("sidebar.menu")}
                      title={t("sidebar.menu")}
                      onClick={(e) => openContextMenu(e, root, readOnly, entry)}
                    >
                      <MoreIcon size={14} />
                    </button>
                  )}
                </div>
              </>
            )}
          </div>
          <AnimatePresence initial={false}>
            {entry.is_dir && isExp && (
              <motion.div
                key="children"
                className="wb-tree-children"
                variants={treeCollapse}
                initial="closed"
                animate="open"
                exit="closed"
                style={{ overflow: "hidden" }}
              >
                {renderEntries(root, entry.path, readOnly)}
              </motion.div>
            )}
          </AnimatePresence>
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
        <div className="wb-search-row">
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
            {!filter && <kbd className="wb-search-kbd">{COMMAND_PALETTE_SHORTCUT}</kbd>}
          </div>
          {onCollapse && (
            <button
              type="button"
              className="wb-square-btn"
              title={t("wb.collapseFileList")}
              aria-label={t("wb.collapseFileList")}
              onClick={onCollapse}
            >
              <CtxIcon kind="panelClose" />
            </button>
          )}
        </div>
        <div className="wb-explorer-toolbar">
          <div className="wb-explorer-btns">
            {targetRoot && !targetRoot.read_only && !forceReadOnly && (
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
            {activePath ? (
              <a
                className="wb-icon-btn"
                title={t("wb.download")}
                href={workspaceWorkbench.downloadUrl(sessionId, activePath, activeRoot || undefined, worktreeId)}
                download
              >
                <CtxIcon kind="download" />
              </a>
            ) : (
              <button type="button" className="wb-icon-btn" title={t("wb.download")} disabled>
                <CtxIcon kind="download" />
              </button>
            )}
          </div>
          <div className="wb-explorer-btns">
            <button
              type="button"
              className="wb-icon-btn"
              title={t("wb.reload")}
              aria-label={t("wb.reload")}
              onClick={onChanged}
            >
              {Object.values(loadingKeys).some(Boolean) ? <Spinner size={12} /> : <RefreshIcon size={13} />}
            </button>
            <button
              type="button"
              className={`wb-icon-btn ${showHidden ? "" : "active"}`}
              title={t("wb.hideHidden")}
              aria-label={t("wb.hideHidden")}
              aria-pressed={!showHidden}
              onClick={() => setShowHidden((v) => !v)}
            >
              <CtxIcon kind={showHidden ? "eye" : "eyeOff"} />
            </button>
            <button
              type="button"
              className="wb-icon-btn"
              title={t("wb.collapseAllFolders")}
              aria-label={t("wb.collapseAllFolders")}
              onClick={() =>
                setExpanded((prev) => {
                  const next: Record<string, boolean> = {};
                  for (const k of Object.keys(prev)) next[k] = k.endsWith("::") ? prev[k] : false;
                  return next;
                })
              }
            >
              <CtxIcon kind="collapseAll" />
            </button>
          </div>
        </div>
        <AnimatePresence initial={false}>
          {createMode && (
            <motion.div
              key="create-bar"
              className="wb-create-bar"
              variants={treeCollapse}
              initial="closed"
              animate="open"
              exit="closed"
              style={{ overflow: "hidden" }}
            >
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
            </motion.div>
          )}
        </AnimatePresence>
      </div>

      <div className="wb-tree-scroll">
        {roots.map((r) => {
          const rk = dirKey(r.alias, "");
          const isRootLoaded = rk in children;
          const isRootInitialLoading = !!loadingKeys[rk] && !isRootLoaded;
          const isExp = (expanded[rk] ?? true) && isRootLoaded;
          const isRootCtx = ctxMenu?.root === r.alias && ctxMenu?.entry === null;
          const effectiveReadOnly = r.read_only || (r.alias === activeRoot && forceReadOnly);
          const isRootDrop = dropTarget?.root === r.alias && dropTarget?.dir === "";
          return (
            <div key={r.alias || r.path} className="wb-root-group">
              <button
                type="button"
                className={`wb-root-row ${isRootCtx ? "ctx-target" : ""} ${isRootDrop ? "drop-target" : ""}`}
                onClick={() => toggleDir(r.alias, "")}
                onContextMenu={(e) => openContextMenu(e, r.alias, effectiveReadOnly, null)}
                onDragOver={(e) => {
                  if (!canDropInto(dragItem, r.alias, "", effectiveReadOnly)) return;
                  e.preventDefault();
                  e.dataTransfer.dropEffect = "move";
                  if (dropTarget?.root !== r.alias || dropTarget?.dir !== "") {
                    setDropTarget({ root: r.alias, dir: "" });
                  }
                }}
                onDragLeave={() => {
                  if (dropTarget?.root === r.alias && dropTarget?.dir === "") {
                    setDropTarget(null);
                  }
                }}
                onDrop={(e) => {
                  if (!dragItem || !canDropInto(dragItem, r.alias, "", effectiveReadOnly)) return;
                  e.preventDefault();
                  const item = dragItem;
                  setDragItem(null);
                  setDropTarget(null);
                  void handleMoveEntry(item, "");
                }}
              >
                <span className="wb-root-left">
                  <span className="wb-tree-chev">
                    {isRootInitialLoading ? <Spinner size={12} /> : <ChevIcon open={isExp} />}
                  </span>
                  <span className="wb-root-dot" aria-hidden="true" />
                  <span className="wb-root-label">{r.label}</span>
                </span>
                <span className="wb-root-meta mono">
                  {r.ssh_host ? "SSH" : effectiveReadOnly ? t("wb.readOnly") : "root"}
                </span>
              </button>
              <AnimatePresence initial={false}>
                {isExp && (
                  <motion.div
                    key="root-children"
                    className="wb-tree-children"
                    variants={treeCollapse}
                    initial="closed"
                    animate="open"
                    exit="closed"
                    style={{ overflow: "hidden" }}
                  >
                    {renderEntries(r.alias, "", effectiveReadOnly)}
                  </motion.div>
                )}
              </AnimatePresence>
            </div>
          );
        })}
      </div>

      {createPortal(
        <AnimatePresence>
          {ctxMenu && (
            <motion.div
              ref={ctxMenuRef}
              key="ctx-menu"
              className="wb-ctx-menu"
              role="menu"
              style={{ top: ctxMenu.y, left: ctxMenu.x }}
              variants={reduced ? undefined : menuVariants}
              initial={reduced ? false : "hidden"}
              animate={reduced ? undefined : "shown"}
              exit={reduced ? undefined : "exit"}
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
                  href={workspaceWorkbench.downloadUrl(
                    sessionId,
                    ctxMenu.entry.path,
                    ctxMenu.root || undefined,
                    wtForRoot(ctxMenu.root),
                  )}
                  download
                  onClick={() => setCtxMenu(null)}
                >
                  <span className="wb-ctx-ico"><CtxIcon kind="download" /></span>
                  <span className="wb-ctx-label">{t("wb.download")}</span>
                </a>
              )}
            </>
          )}
          {!ctxMenu.readOnly && clipboard && clipboard.root === ctxMenu.root && (
            <button
              type="button"
              role="menuitem"
              className="wb-ctx-item"
              onClick={() => {
                const r = ctxMenu.root;
                const d = ctxTargetDir;
                setCtxMenu(null);
                void handlePaste(r, d);
              }}
            >
              <span className="wb-ctx-ico"><CtxIcon kind="copy" /></span>
              <span className="wb-ctx-label">{t("wb.paste")}</span>
              <span className="wb-ctx-kbd">⌘V</span>
            </button>
          )}
          {ctxMenu.entry && !ctxMenu.readOnly && (
            <>
              <div className="wb-ctx-sep" />
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  const e = ctxMenu.entry!;
                  setClipboard({ mode: "cut", root: ctxMenu.root, path: e.path, name: e.name, isDir: e.is_dir });
                  setCtxMenu(null);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="rename" /></span>
                <span className="wb-ctx-label">{t("wb.cut")}</span>
                <span className="wb-ctx-kbd">⌘X</span>
              </button>
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  const e = ctxMenu.entry!;
                  setClipboard({ mode: "copy", root: ctxMenu.root, path: e.path, name: e.name, isDir: e.is_dir });
                  setCtxMenu(null);
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="copy" /></span>
                <span className="wb-ctx-label">{t("wb.copy")}</span>
                <span className="wb-ctx-kbd">⌘C</span>
              </button>
              <button
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                onClick={() => {
                  const e = ctxMenu.entry!;
                  const r = ctxMenu.root;
                  setCtxMenu(null);
                  void handleCopyInto({ root: r, path: e.path, name: e.name, isDir: e.is_dir }, parentDirOf(e.path));
                }}
              >
                <span className="wb-ctx-ico"><CtxIcon kind="newFile" /></span>
                <span className="wb-ctx-label">{t("wb.duplicate")}</span>
              </button>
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
            </motion.div>
          )}
        </AnimatePresence>,
        document.body,
      )}
    </div>
  );
}
