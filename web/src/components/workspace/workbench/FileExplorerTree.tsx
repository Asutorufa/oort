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
  const fileUploadRef = useRef<HTMLInputElement>(null);

  const dirKey = (root: string, path: string) => `${root}::${path}`;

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

  const renderEntries = (root: string, path: string, readOnly: boolean, depth: number) => {
    const k = dirKey(root, path);
    const list = children[k] ?? [];
    const filtered = needle
      ? list.filter((e) => e.is_dir || e.name.toLowerCase().includes(needle) || e.path.toLowerCase().includes(needle))
      : list;

    if (loadingKeys[k] && list.length === 0) {
      return <div className="wb-tree-empty" style={{ paddingLeft: 12 + depth * 12 }}>…</div>;
    }
    if (filtered.length === 0) {
      return <div className="wb-tree-empty" style={{ paddingLeft: 12 + depth * 12 }}>{t("wb.emptyDir")}</div>;
    }

    return filtered.map((entry) => {
      const isSelected = activeRoot === root && activePath === entry.path;
      const isExp = !!expanded[dirKey(root, entry.path)];
      const isRen = renaming?.root === root && renaming?.path === entry.path;

      return (
        <div key={entry.path}>
          <div
            className={`wb-tree-row ${isSelected ? "selected" : ""} ${entry.ignored ? "ignored" : ""}`}
            style={{ paddingLeft: 8 + depth * 12 }}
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
                  <span className="wb-tree-chev">{entry.is_dir ? (isExp ? "▾" : "▸") : "·"}</span>
                  <span className="wb-tree-name mono">{entry.name}</span>
                </button>
                <div className="wb-tree-meta">
                  {entry.ignored && <span className="wb-git-badge ign">ign</span>}
                  {!entry.ignored && entry.git_status && (
                    <span className={`wb-git-badge st-${entry.git_status.toLowerCase()}`}>{entry.git_status}</span>
                  )}
                  <span className="wb-row-actions">
                    {!entry.is_dir && (
                      <button
                        type="button"
                        className="wb-mini-btn"
                        title={t("wb.quoteToChat")}
                        onClick={() => onQuotePath(root, entry.path)}
                      >
                        @
                      </button>
                    )}
                    {!readOnly && (
                      <>
                        <button
                          type="button"
                          className="wb-mini-btn"
                          title={t("wb.rename")}
                          onClick={() => setRenaming({ root, path: entry.path, next: entry.path })}
                        >
                          ✎
                        </button>
                        <button
                          type="button"
                          className="wb-mini-btn danger"
                          title={t("wb.delete")}
                          onClick={() => void handleDelete(root, entry)}
                        >
                          ×
                        </button>
                      </>
                    )}
                  </span>
                </div>
              </>
            )}
          </div>
          {entry.is_dir && isExp && renderEntries(root, entry.path, readOnly, depth + 1)}
        </div>
      );
    });
  };

  return (
    <div className="wb-explorer">
      <div className="wb-explorer-top">
        <div className="wb-search-box">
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
                  +F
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
                  +D
                </button>
                <button
                  type="button"
                  className="wb-icon-btn"
                  title={t("wb.upload")}
                  onClick={() => fileUploadRef.current?.click()}
                >
                  ↑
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
                ↓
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
          return (
            <div key={r.alias || r.path} className="wb-root-group">
              <button
                type="button"
                className="wb-root-row"
                onClick={() => toggleDir(r.alias, "")}
              >
                <span className="wb-tree-chev">{isExp ? "▾" : "▸"}</span>
                <span className="wb-root-label">{r.label}</span>
                {r.ssh_host && <span className="wb-root-tag mono">SSH</span>}
                {r.read_only && <span className="wb-root-tag">{t("wb.readOnly")}</span>}
              </button>
              {isExp && renderEntries(r.alias, "", r.read_only, 1)}
            </div>
          );
        })}
      </div>
    </div>
  );
}
