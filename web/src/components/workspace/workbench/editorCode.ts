/** What the code editor can do with the code it shows (#268); provided by `useWorkbenchCode`. */

import type {
  DefinitionLocation,
  LspDiagnostic,
  LspFeatures,
  LspSyncResponse,
  NavKind,
  SymbolEntry,
} from "../../../api/workspaceLsp";

/** A place in the open document. */
export interface CodePosition {
  line: number;
  col: number;
  symbol: string;
  lineText: string;
}

export interface LocationPickerState {
  kind: NavKind;
  items: DefinitionLocation[];
  /** Where the request was made. */
  at: CodePosition;
  truncated: boolean;
  /** Found by text search, not by a language server. */
  heuristic: boolean;
}

export interface EditorCode {
  picker: LocationPickerState | null;
  /** A navigation request is running. */
  busy: boolean;
  /** Status and diagnostics of the document; `null` until the first answer. */
  lsp: LspSyncResponse | null;
  features: LspFeatures;
  navigate: (kind: NavKind, at: CodePosition) => void;
  pick: (loc: DefinitionLocation) => void;
  dismiss: () => void;
  back?: () => void;
  forward?: () => void;
  hover: (at: CodePosition, signal: AbortSignal) => Promise<string | null>;
  /** The outline of the document, or the symbols of its project matching `query`. */
  symbols: (query: string | null, signal: AbortSignal) => Promise<SymbolEntry[]>;
  openSymbol: (symbol: SymbolEntry, from: CodePosition) => void;
  /** The formatted text, or `null` when there is nothing to change. */
  format: () => Promise<string | null>;
  canRename: (at: CodePosition) => Promise<boolean>;
  /** Resolves to whether the symbol was renamed. */
  rename: (at: CodePosition, newName: string) => Promise<boolean>;
  sendDiagnostics: (diagnostics: LspDiagnostic[]) => void;
}

export const NO_LSP_FEATURES: LspFeatures = {
  references: false,
  implementation: false,
  type_definition: false,
  call_hierarchy: false,
  hover: false,
  document_symbols: false,
  workspace_symbols: false,
  formatting: false,
  rename: false,
};
