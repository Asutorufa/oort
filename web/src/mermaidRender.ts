/**
 * The page a headless browser of the server opens to draw the Mermaid diagrams that a caller of the
 * share API sent no picture of (#324). See `crates/server/src/share/render.rs`.
 */
import type { ShareLook } from "./api/share";
import { svgBase64Url } from "./lib/share/capture";
import { drawDiagram } from "./lib/share/diagram";
import type { ThemeName } from "./theme/ThemeProvider";
import "./theme/tokens.css";
import "./styles/message.css";

interface Job {
  sources: string[];
  look: ShareLook;
}

const ticket = location.hash.slice(1);

const post = (path: string, body?: unknown) =>
  fetch(`/${path}/${ticket}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body ?? null) });

async function run() {
  const { sources, look } = (await (await post("job")).json()) as Job;
  const root = document.documentElement;
  Object.assign(root.dataset, { theme: look.theme, mode: look.mode, surface: look.surface });
  root.lang = look.lang;
  // One by one, so that a slow diagram does not take the finished ones with it.
  for (const [index, source] of sources.entries()) {
    const svg = await drawDiagram(source, look.mode, look.theme as ThemeName);
    if (svg) await post("drawn", { index, image: svgBase64Url(svg) });
  }
}

void run().finally(() => post("done"));
