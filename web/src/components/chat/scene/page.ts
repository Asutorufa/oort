import type { BuiltinId } from "./scenes";

/**
 * The page of a built-in chat scene (#309): its scripts, one after the other, around one canvas.
 * It runs in a sandboxed frame, loads nothing and knows only what the app posts to it (`bridge.ts`).
 * No `color-scheme`: a frame is see-through only while its scheme is that of the app's frame.
 */
export function scenePage(...scripts: string[]): string {
  return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'">
<style>
html, body { margin: 0; height: 100%; overflow: hidden; background: transparent; }
canvas { display: block; width: 100%; height: 100%; }
</style>
</head>
<body>
<canvas id="c"></canvas>
<script>
"use strict";
${scripts.join("\n")}
</script>
</body>
</html>
`;
}

const kit = () => import("./builtin/kit.js?raw");
const litter = () => import("./builtin/litter.js?raw");
const SCRIPTS: Record<BuiltinId | "own", () => Promise<{ default: string }>[]> = {
  "spring-sakura": () => [kit(), litter(), import("./builtin/spring.js?raw")],
  "summer-water": () => [kit(), import("./builtin/summer.js?raw")],
  "autumn-leaves": () => [kit(), litter(), import("./builtin/autumn.js?raw")],
  "winter-snow": () => [kit(), import("./builtin/winter.js?raw")],
  own: () => [kit(), import("./builtin/own.js?raw")],
};

/** Loaded when the scene is shown. */
export async function loadScene(id: BuiltinId | "own"): Promise<string> {
  return scenePage(...(await Promise.all(SCRIPTS[id]())).map((m) => m.default));
}
