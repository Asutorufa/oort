import assert from "node:assert/strict";
import { test } from "node:test";
import { crc32, inflateSync } from "node:zlib";
import { encodePng } from "./png.ts";

test("strips become one PNG with every row in its place", async () => {
  const [width, height] = [3, 7];
  const pixels = Uint8ClampedArray.from({ length: width * height * 4 }, (_, i) => (i * 37) % 256);
  const asked: number[][] = [];
  const blob = await encodePng(width, height, 3, (y, rows) => {
    asked.push([y, rows]);
    return pixels.slice(y * width * 4, (y + rows) * width * 4);
  });
  assert.deepEqual(asked, [[0, 3], [3, 3], [6, 1]]);
  assert.equal(blob.type, "image/png");

  const png = Buffer.from(await blob.arrayBuffer());
  assert.equal(png.subarray(1, 4).toString(), "PNG");
  const data: Buffer[] = [];
  const types: string[] = [];
  for (let at = 8; at < png.length; ) {
    const end = at + 8 + png.readUInt32BE(at);
    const type = png.toString("latin1", at + 4, at + 8);
    assert.equal(png.readUInt32BE(end), crc32(png.subarray(at + 4, end)));
    if (type === "IHDR") assert.deepEqual([png.readUInt32BE(at + 8), png.readUInt32BE(at + 12)], [width, height]);
    if (type === "IDAT") data.push(png.subarray(at + 8, end));
    if (types.at(-1) !== type) types.push(type);
    at = end + 4;
  }
  assert.deepEqual(types, ["IHDR", "IDAT", "IEND"]);

  const raw = inflateSync(Buffer.concat(data));
  const stride = width * 4;
  const back = new Uint8ClampedArray(pixels.length);
  for (let y = 0; y < height; y++) {
    assert.equal(raw[y * (stride + 1)], 2);
    for (let x = 0; x < stride; x++) back[y * stride + x] = (raw[y * (stride + 1) + 1 + x] + (y ? back[(y - 1) * stride + x] : 0)) & 0xff;
  }
  assert.deepEqual(back, pixels);
});

test("a picture that cannot be drawn fails instead of hanging", async () => {
  await assert.rejects(
    encodePng(1, 1, 1, () => {
      throw new Error("no canvas");
    }),
    /no canvas/,
  );
});
