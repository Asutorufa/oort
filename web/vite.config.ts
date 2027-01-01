import { readFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const pkg = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8")) as { version?: string };
const appVersion = pkg.version ?? "0.1.0";

// `npm run dev` proxies the API to the Rust server (OORT_ADDR, default 127.0.0.1:3000).
const backend = process.env.OORT_BACKEND ?? "http://127.0.0.1:3000";

/** Minimal CRC32 for PNG chunk generation (zero external dependencies). */
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf: Uint8Array): number {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  out[4] = type.charCodeAt(0);
  out[5] = type.charCodeAt(1);
  out[6] = type.charCodeAt(2);
  out[7] = type.charCodeAt(3);
  out.set(data, 8);
  view.setUint32(8 + data.length, crc32(out.subarray(4, 8 + data.length)));
  return out;
}

/** Renders Oort's dual-arc brand mark into an anti-aliased RGBA PNG buffer. */
function renderOortIconPng(size: number, maskable: boolean): Uint8Array {
  const raw = new Uint8Array(size * (1 + size * 4));
  const cx = size / 2;
  const cy = size / 2;
  // Safe zone for maskable icons is the inner 80%; standard icons use a slightly tighter margin.
  const scale = (maskable ? 0.64 : 0.78) * (size / 24);
  const bg = { r: 47, g: 107, b: 82 }; // Oort Forest accent (#2F6B52)
  const fg = { r: 255, g: 255, b: 255 };
  const cornerR = maskable ? 0 : size * 0.22;

  const arcCoverage = (px: number, py: number, radius: number, strokeW: number, startAngle: number, endAngle: number): number => {
    const dx = px - cx;
    const dy = py - cy;
    const dist = Math.hypot(dx, dy);
    const half = (strokeW * scale) / 2;
    const r = radius * scale;
    const radialDist = Math.abs(dist - r) - half;
    let angle = Math.atan2(dy, dx);
    // Normalize angle into [startAngle, startAngle + 2π)
    while (angle < startAngle) angle += Math.PI * 2;
    while (angle >= startAngle + Math.PI * 2) angle -= Math.PI * 2;
    const span = endAngle - startAngle;
    let d: number;
    if (angle <= span) {
      d = radialDist;
    } else {
      // Rounded endcaps at startAngle and endAngle
      const x1 = cx + Math.cos(startAngle) * r;
      const y1 = cy + Math.sin(startAngle) * r;
      const x2 = cx + Math.cos(endAngle) * r;
      const y2 = cy + Math.sin(endAngle) * r;
      d = Math.min(Math.hypot(px - x1, py - y1), Math.hypot(px - x2, py - y2)) - half;
    }
    return Math.max(0, Math.min(1, 0.5 - d));
  };

  for (let y = 0; y < size; y++) {
    const rowOff = y * (1 + size * 4);
    raw[rowOff] = 0; // filter: None
    for (let x = 0; x < size; x++) {
      const px = x + 0.5;
      const py = y + 0.5;

      // Rounded-square alpha for non-maskable icons
      let bgAlpha = 1;
      if (cornerR > 0) {
        const qx = Math.abs(px - cx) - (cx - cornerR);
        const qy = Math.abs(py - cy) - (cy - cornerR);
        const sd = Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - cornerR;
        bgAlpha = Math.max(0, Math.min(1, 0.5 - sd));
      }

      // Outer primary arc (135° -> 315°), outer faint arc (315° -> 495°), inner arc (-45° -> 135°)
      const outerMain = arcCoverage(px, py, 9, 2.4, (3 * Math.PI) / 4, (7 * Math.PI) / 4);
      const outerFaint = arcCoverage(px, py, 9, 2.4, (7 * Math.PI) / 4, (11 * Math.PI) / 4) * 0.35;
      const innerMain = arcCoverage(px, py, 4.5, 2.2, -Math.PI / 4, (3 * Math.PI) / 4);
      const ink = Math.min(1, Math.max(outerMain, outerFaint, innerMain));

      const r = Math.round(bg.r * (1 - ink) + fg.r * ink);
      const g = Math.round(bg.g * (1 - ink) + fg.g * ink);
      const b = Math.round(bg.b * (1 - ink) + fg.b * ink);
      const a = Math.round(bgAlpha * 255);

      const off = rowOff + 1 + x * 4;
      raw[off] = r;
      raw[off + 1] = g;
      raw[off + 2] = b;
      raw[off + 3] = a;
    }
  }

  const ihdr = new Uint8Array(13);
  const ihdrView = new DataView(ihdr.buffer);
  ihdrView.setUint32(0, size);
  ihdrView.setUint32(4, size);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const idat = deflateSync(raw, { level: 6 });

  const sig = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]);
  const c1 = pngChunk("IHDR", ihdr);
  const c2 = pngChunk("IDAT", idat);
  const c3 = pngChunk("IEND", new Uint8Array(0));
  const png = new Uint8Array(sig.length + c1.length + c2.length + c3.length);
  png.set(sig, 0);
  png.set(c1, sig.length);
  png.set(c2, sig.length + c1.length);
  png.set(c3, sig.length + c1.length + c2.length);
  return png;
}

const PWA_ICONS: { path: string; size: number; maskable: boolean }[] = [
  { path: "icons/icon-192.png", size: 192, maskable: false },
  { path: "icons/icon-512.png", size: 512, maskable: false },
  { path: "icons/icon-maskable-512.png", size: 512, maskable: true },
  { path: "apple-touch-icon.png", size: 180, maskable: true },
];

function pwaIconsPlugin(): Plugin {
  const cache = new Map<string, Uint8Array>();
  const getIcon = (path: string, size: number, maskable: boolean) => {
    let buf = cache.get(path);
    if (!buf) {
      buf = renderOortIconPng(size, maskable);
      cache.set(path, buf);
    }
    return buf;
  };
  return {
    name: "oort-pwa-icons",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const clean = (req.url ?? "").split("?")[0].replace(/^\/+/, "");
        const spec = PWA_ICONS.find((i) => i.path === clean);
        if (!spec) return next();
        const buf = getIcon(spec.path, spec.size, spec.maskable);
        res.setHeader("Content-Type", "image/png");
        res.setHeader("Cache-Control", "public, max-age=3600");
        res.end(buf);
      });
    },
    generateBundle() {
      for (const spec of PWA_ICONS) {
        this.emitFile({
          type: "asset",
          fileName: spec.path,
          source: getIcon(spec.path, spec.size, spec.maskable),
        });
      }
    },
  };
}

export default defineConfig({
  define: {
    __OORT_VERSION__: JSON.stringify(appVersion),
  },
  plugins: [react(), pwaIconsPlugin()],
  build: {
    rollupOptions: {
      // The second page is opened by a headless browser of the server (#324), never by a person.
      input: ["index.html", "mermaid-render.html"],
    },
  },
  server: {
    proxy: {
      // Read-only shared pages (#305).
      "/s/": { target: backend, changeOrigin: true },
      "/api": {
        target: backend,
        changeOrigin: true,
        // The terminal drawer's WebSocket (#107). The server only accepts its own origin, so
        // dev requests present the backend's.
        ws: true,
        configure: (proxy) => {
          const origin = new URL(backend).origin;
          proxy.on("proxyReq", (req) => {
            if (req.getHeader("origin")) req.setHeader("origin", origin);
          });
          proxy.on("proxyReqWs", (req) => req.setHeader("origin", origin));
        },
      },
    },
  },
});
