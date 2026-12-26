import { useEffect, useMemo, useState } from "react";
import { plugins, PLUGINS_CHANGED } from "../../../api/plugins";
import { useResource } from "../../../hooks/useResource";
import { allScenes } from "./scenes";

/**
 * The built-in scenes and those of the active plugins, or null until it is known which there are.
 * `version` goes up when plugins changed: then the page of a scene may be another one, too.
 */
export function useScenes() {
  const { data, error, reload } = useResource(plugins.scenes);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    const update = () => {
      setVersion((v) => v + 1);
      void reload();
    };
    window.addEventListener(PLUGINS_CHANGED, update);
    return () => window.removeEventListener(PLUGINS_CHANGED, update);
  }, [reload]);
  // Without an answer there are still the built-in ones.
  const list = data ?? (error === null ? null : NONE);
  return { scenes: useMemo(() => list && allScenes(list, plugins.sceneUrl), [list]), version };
}

const NONE: never[] = [];
