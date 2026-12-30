import type { ReactNode } from "react";
import {
  ArchiveIcon,
  BoltIcon,
  BotIcon,
  BrainIcon,
  ChartIcon,
  CubeIcon,
  FolderIcon,
  GlobeIcon,
  LayersIcon,
  LockIcon,
  PaletteIcon,
  ShieldIcon,
  SparkIcon,
  StarIcon,
  TerminalIcon,
} from "../../brand/Icons";

/** Curated editorial color palette for notebooks and sections. */
export const LIBRARY_COLORS = [
  "#6366f1", // indigo
  "#0284c7", // sky
  "#14b8a6", // teal
  "#10b981", // emerald
  "#d97706", // amber
  "#c2593e", // terracotta
  "#e11d48", // rose
  "#8b5cf6", // violet
  "#64748b", // slate
  "#52525b", // graphite
] as const;

interface NotebookIconOption {
  id: string;
  label: string;
}

export const NOTEBOOK_ICONS: NotebookIconOption[] = [
  { id: "", label: "Dot" },
  { id: "folder", label: "Folder" },
  { id: "layers", label: "Layers" },
  { id: "spark", label: "Spark" },
  { id: "brain", label: "Brain" },
  { id: "cube", label: "Cube" },
  { id: "terminal", label: "Terminal" },
  { id: "globe", label: "Globe" },
  { id: "chart", label: "Chart" },
  { id: "bot", label: "Bot" },
  { id: "bolt", label: "Bolt" },
  { id: "star", label: "Star" },
  { id: "shield", label: "Shield" },
  { id: "palette", label: "Palette" },
  { id: "lock", label: "Lock" },
  { id: "archive", label: "Archive" },
];

function renderPresetIcon(id: string, size: number): ReactNode {
  switch (id) {
    // The built-in notebook's, not one to pick.
    case "inbox":
    case "folder":
      return <FolderIcon size={size} />;
    case "layers":
      return <LayersIcon size={size} />;
    case "spark":
      return <SparkIcon size={size} />;
    case "brain":
      return <BrainIcon size={size} />;
    case "cube":
      return <CubeIcon size={size} />;
    case "terminal":
      return <TerminalIcon size={size} />;
    case "globe":
      return <GlobeIcon size={size} />;
    case "chart":
      return <ChartIcon size={size} />;
    case "bot":
      return <BotIcon size={size} />;
    case "bolt":
      return <BoltIcon size={size} />;
    case "star":
      return <StarIcon size={size} />;
    case "shield":
      return <ShieldIcon size={size} />;
    case "palette":
      return <PaletteIcon size={size} />;
    case "lock":
      return <LockIcon size={size} />;
    case "archive":
      return <ArchiveIcon size={size} />;
    default:
      return null;
  }
}

/** Renders a notebook's icon (custom SVG key, emoji fallback, or default color dot). */
export function NotebookGlyph({
  icon,
  color,
  size = 13,
}: {
  icon?: string | null;
  color?: string | null;
  size?: number;
}) {
  const tint = color || "var(--accent)";
  const trimmed = icon?.trim() ?? "";
  if (!trimmed || trimmed === "dot") {
    return <span className="lib-sec-dot" style={{ background: tint }} />;
  }
  const preset = renderPresetIcon(trimmed, size);
  if (preset) {
    return (
      <span className="lib-nb-glyph" style={{ color: tint }} aria-hidden="true">
        {preset}
      </span>
    );
  }
  return (
    <span className="lib-nb-emoji" aria-hidden="true">
      {trimmed}
    </span>
  );
}
