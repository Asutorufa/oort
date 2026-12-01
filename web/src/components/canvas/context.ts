import { createContext, useContext } from "react";
import type { CanvasKind } from "./model";

export interface OpenCodeCanvasArgs {
  kind: CanvasKind;
  content: string;
  title?: string;
}

export const CanvasOpenContext = createContext<((args: OpenCodeCanvasArgs) => void) | null>(null);

export const useOpenInCanvas = () => useContext(CanvasOpenContext);
