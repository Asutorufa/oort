import { useEffect, useRef, useState } from "react";
import { modelCatalog, type CatalogModel } from "../api/modelCatalog";
import { Answers } from "../lib/answers";

const answers = new Answers<CatalogModel[]>();

/** After the catalog was renewed. */
export const forgetListedModels = () => answers.forget();

/**
 * The models the catalog knows of a vendor; undefined until known. `page`: what is being edited, or
 * null for nothing. Its last list stays while its base URL is typed, but never on another page.
 */
export function useListedModels(page: string | null, vendor: string, baseUrl: string): CatalogModel[] | undefined {
  const key = JSON.stringify([vendor, baseUrl]);
  const scope = page && JSON.stringify([page, vendor]);
  const [known, setKnown] = useState<{ scope: string; models: CatalogModel[] } | null>(null);
  const last = useRef<string | null>(null);

  useEffect(() => {
    const typing = last.current === scope;
    last.current = scope;
    if (!scope) return;
    let live = true;
    const load = () => {
      answers.ask(key, () => modelCatalog.models(vendor, baseUrl)).then(
        (models) => live && setKnown({ scope, models }),
        () => live && setKnown({ scope, models: [] }),
      );
    };
    const timer = typing && !answers.has(key) ? setTimeout(load, 300) : void load();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [scope, key]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!scope) return undefined;
  return answers.get(key) ?? (known?.scope === scope ? known.models : undefined);
}
