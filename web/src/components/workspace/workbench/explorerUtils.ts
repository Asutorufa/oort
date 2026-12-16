/** Pure helpers for FileExplorerTree drag-and-drop move and copy/duplicate naming. */

export interface DragEntry {
  root: string;
  path: string;
  name: string;
  isDir: boolean;
}

export interface ExplorerClipboard extends DragEntry {
  mode: "copy" | "cut";
}

export function parentDirOf(path: string): string {
  return path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
}

export function joinDir(dir: string, name: string): string {
  return dir ? `${dir}/${name}` : name;
}

/** Picks a non-conflicting copy name (e.g. `foo copy.ts`, `foo copy 2.ts`) against `existingNames`. */
export function uniqueCopyName(name: string, isDir: boolean, existingNames: Set<string>): string {
  if (!existingNames.has(name)) return name;
  const dot = !isDir ? name.lastIndexOf(".") : -1;
  const stem = dot > 0 ? name.slice(0, dot) : name;
  const ext = dot > 0 ? name.slice(dot) : "";
  let cand = `${stem} copy${ext}`;
  let idx = 2;
  while (existingNames.has(cand)) {
    cand = `${stem} copy ${idx}${ext}`;
    idx += 1;
  }
  return cand;
}

export function canDropInto(
  item: DragEntry | null,
  targetRootAlias: string,
  targetDir: string,
  readOnly: boolean,
): boolean {
  if (!item || readOnly || item.root !== targetRootAlias) return false;
  if (parentDirOf(item.path) === targetDir) return false;
  if (item.isDir && (targetDir === item.path || targetDir.startsWith(`${item.path}/`))) return false;
  return true;
}
