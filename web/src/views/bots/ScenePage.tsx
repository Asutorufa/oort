import { useT } from "../../i18n";

/** The page of a scene a bot made for itself, to read: it would run, though confined. */
export function ScenePage({ html }: { html: string }) {
  const t = useT();
  const kb = Math.max(0.1, html.length / 1024).toFixed(1);
  return (
    <details className="scene-page">
      <summary>{t("bots.scenePage", { kb })}</summary>
      <pre>{html}</pre>
    </details>
  );
}
