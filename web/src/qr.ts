import { encode } from "uqr";

export interface QrDrawing {
  /** Width and height in squares, with the empty edge that readers need. */
  size: number;
  /** The dark squares, as the "d" of an SVG path. */
  path: string;
}

/** Made in the browser, because these codes hold secrets. */
export function drawQr(text: string): QrDrawing {
  const { data, size } = encode(text, { ecc: "M", border: 4 });
  let path = "";
  data.forEach((row, y) => {
    for (let x = 0; x < size; x += 1) {
      if (!row[x]) continue;
      const start = x;
      while (row[x + 1]) x += 1;
      const width = x + 1 - start;
      path += `M${start} ${y}h${width}v1h-${width}z`;
    }
  });
  return { size, path };
}
