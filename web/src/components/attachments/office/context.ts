import { createContext, useContext } from "react";
import type { Delivered } from "../deliverables";

/** The side pane that previews Office documents, where the chat provides one. */
export interface OfficePreview {
  /** Opens `file` in the pane, or closes the pane when it is the file already shown. */
  toggle: (file: Delivered) => void;
  /** Attachment shown in the pane now. */
  activeId: string | null;
}

export const OfficePreviewContext = createContext<OfficePreview | null>(null);

export const useOfficePreview = () => useContext(OfficePreviewContext);
