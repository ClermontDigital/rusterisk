import assert from "node:assert/strict";
import { test } from "node:test";

import { encode } from "uqr";

import { drawQr } from "./qr.ts";

test("the drawing has exactly the squares of the code", () => {
  const text = "https://pbx.example/pair#code=abcdefghijklmnopqrstuvwxyz";
  const { size, path } = drawQr(text);
  const drawn = Array.from({ length: size }, () => Array<boolean>(size).fill(false));
  for (const [, x, y, width] of path.matchAll(/M(\d+) (\d+)h(\d+)v1h-\d+z/g)) {
    drawn[Number(y)]?.fill(true, Number(x), Number(x) + Number(width));
  }
  assert.deepEqual(drawn, encode(text, { ecc: "M", border: 4 }).data);
});

test("the edge that readers need is empty", () => {
  const { size, path } = drawQr("otpauth://totp/x?secret=ABC");
  for (const [, x, y, width] of path.matchAll(/M(\d+) (\d+)h(\d+)/g)) {
    assert.ok(Number(x) >= 4 && Number(y) >= 4);
    assert.ok(Number(x) + Number(width) <= size - 4 && Number(y) < size - 4);
  }
});
