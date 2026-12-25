/**
 * Writes a PNG from rows as they come (#305). A browser encodes a canvas only as a whole, and no
 * canvas is as tall as a long conversation at full size; here one strip is in memory at a time.
 */
const SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

const CRC = Uint32Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});

function chunk(type: string, data: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(data.length + 12);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  for (let i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
  out.set(data, 8);
  let crc = 0xffffffff;
  for (let i = 4; i < data.length + 8; i++) crc = CRC[(crc ^ out[i]) & 0xff] ^ (crc >>> 8);
  view.setUint32(data.length + 8, ~crc >>> 0);
  return out;
}

/** RGBA rows as PNG scanlines, each as its difference to the row above (filter 2, "Up"). */
function scanlines(rgba: Uint8ClampedArray, stride: number, above: Uint8ClampedArray): Uint8Array<ArrayBuffer> {
  const rows = rgba.length / stride;
  const out = new Uint8Array(rgba.length + rows);
  let o = 0;
  for (let y = 0; y < rows; y++) {
    const row = y * stride;
    out[o++] = 2;
    if (y === 0) for (let x = 0; x < stride; x++) out[o++] = rgba[x] - above[x];
    else for (let i = row; i < row + stride; i++) out[o++] = rgba[i] - rgba[i - stride];
  }
  return out;
}

/** `read(y, rows)` returns the RGBA pixels of `rows` rows from `y` on; it is asked from top to bottom. */
export async function encodePng(width: number, height: number, stripRows: number, read: (y: number, rows: number) => Uint8ClampedArray): Promise<Blob> {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, width);
  view.setUint32(4, height);
  header.set([8, 6, 0, 0, 0], 8); // 8 bits, RGBA, not interlaced
  const parts: Uint8Array<ArrayBuffer>[] = [Uint8Array.from(SIGNATURE), chunk("IHDR", header)];

  const zlib = new CompressionStream("deflate");
  const collected = (async () => {
    const reader = zlib.readable.getReader();
    for (let r = await reader.read(); !r.done; r = await reader.read()) parts.push(chunk("IDAT", r.value));
  })();
  const writer = zlib.writable.getWriter();
  const written = (async () => {
    const stride = width * 4;
    let above = new Uint8ClampedArray(stride);
    for (let y = 0; y < height; y += stripRows) {
      const rgba = read(y, Math.min(stripRows, height - y));
      // Waiting for each strip keeps the memory small.
      await writer.write(scanlines(rgba, stride, above));
      above = rgba.slice(-stride);
      // A stream alone never lets the page handle a click or repaint.
      await new Promise((next) => setTimeout(next, 0));
    }
    await writer.close();
  })().catch(async (e) => {
    await writer.abort(e).catch(() => undefined);
    throw e;
  });
  await Promise.all([written, collected]);
  parts.push(chunk("IEND", new Uint8Array()));
  return new Blob(parts, { type: "image/png" });
}
