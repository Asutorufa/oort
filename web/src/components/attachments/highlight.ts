/** Loaded only when a code preview opens: the grammars stay out of the first load. */
import { common, createLowlight } from "lowlight";
import type { HastNode } from "./codeLines";

// The same grammars and class names as `rehype-highlight` in Markdown.
const lowlight = createLowlight(common);

/** `null` if the language is not among the grammars. */
export const highlight = (source: string, language: string): HastNode[] | null =>
  lowlight.registered(language) ? (lowlight.highlight(language, source).children as HastNode[]) : null;
