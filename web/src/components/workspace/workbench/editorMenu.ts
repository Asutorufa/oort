import type { NavKind } from "../../../api/workspaceLsp";
import type { T } from "../../../i18n";
import { formatShortcut } from "../../../lib/shortcuts";
import type { EditorMenuItem } from "./EditorContextMenu";
import type { CodePosition, EditorCode } from "./editorCode";

/** The groups of the editor's context menu. What the language server cannot do is left out. */
export function editorMenu({
  t,
  code,
  at,
  readOnly,
  hasSelection,
  ...run
}: {
  t: T;
  code: EditorCode;
  at: CodePosition;
  readOnly: boolean;
  hasSelection: boolean;
  navigate: (kind: NavKind) => () => void;
  openSymbols?: () => void;
  rename: () => void;
  format: () => void;
  cut: () => void;
  copy: () => void;
  paste: () => void;
  selectAll: () => void;
  find: () => void;
  save?: () => void;
  quote?: () => void;
  copyPath: () => void;
}): EditorMenuItem[][] {
  const { features } = code;
  const mod = (key: string) => formatShortcut({ key, mod: true });
  const nav = (kind: NavKind, label: string, keys?: string): EditorMenuItem => ({
    id: kind,
    label,
    keys,
    disabled: !at.symbol,
    run: run.navigate(kind),
  });
  const when = (yes: unknown, ...items: EditorMenuItem[]) => (yes ? items : []);

  return [
    [
      nav("definition", t("wb.goToDefinition"), "F12"),
      nav("references", t("wb.findReferences"), formatShortcut({ key: "F12", shift: true })),
      ...when(features.implementation, nav("implementation", t("wb.goToImplementation"), mod("F12"))),
      ...when(features.type_definition, nav("type_definition", t("wb.goToTypeDefinition"))),
      ...when(
        features.call_hierarchy,
        nav("incoming_calls", t("wb.showCallers")),
        nav("outgoing_calls", t("wb.showCallees")),
      ),
      ...(run.openSymbols
        ? [
            {
              id: "symbol",
              label: t("wb.goToSymbol"),
              keys: formatShortcut({ key: "o", mod: true, shift: true }),
              run: run.openSymbols,
            },
          ]
        : []),
    ],
    [
      {
        id: "back",
        label: t("wb.goBack"),
        keys: formatShortcut({ key: "ArrowLeft", alt: true }),
        disabled: !code.back,
        run: () => code.back?.(),
      },
      {
        id: "forward",
        label: t("wb.goForward"),
        keys: formatShortcut({ key: "ArrowRight", alt: true }),
        disabled: !code.forward,
        run: () => code.forward?.(),
      },
    ],
    [
      ...when(!readOnly && features.rename, {
        id: "rename",
        label: t("wb.renameSymbol"),
        keys: "F2",
        disabled: !at.symbol,
        run: run.rename,
      }),
      ...when(!readOnly && features.formatting, {
        id: "format",
        label: t("wb.formatDocument"),
        keys: formatShortcut({ key: "f", alt: true, shift: true }),
        run: run.format,
      }),
    ],
    [
      ...when(!readOnly, { id: "cut", label: t("wb.cut"), keys: mod("x"), disabled: !hasSelection, run: run.cut }),
      { id: "copy", label: t("wb.copy"), keys: mod("c"), disabled: !hasSelection, run: run.copy },
      ...when(!readOnly, { id: "paste", label: t("wb.paste"), keys: mod("v"), run: run.paste }),
      { id: "all", label: t("wb.selectAll"), keys: mod("a"), run: run.selectAll },
      { id: "find", label: t("wb.findInFile"), keys: mod("f"), run: run.find },
      ...(run.save && !readOnly ? [{ id: "save", label: t("wb.saveFile"), keys: mod("s"), run: run.save }] : []),
    ],
    [
      ...(run.quote ? [{ id: "quote", label: t("wb.quoteToChat"), disabled: !hasSelection, run: run.quote }] : []),
      { id: "path", label: t("wb.copyRelPath"), run: run.copyPath },
    ],
  ];
}
