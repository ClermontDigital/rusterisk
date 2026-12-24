// What "npm run build" made: whether the server can send it, whether a browser takes it under the
// policy that the server sends, and whether it is still small. To run after the build.

import { readdirSync, readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

/** Bytes, a little above what it is today. Whoever plays one message waits for all of it. */
const MOST: Record<string, number> = { js: 380_000, css: 15_000, woff2: 90_000 };

const dist = new URL("../dist/", import.meta.url);
const problems: string[] = [];

const page = readFileSync(new URL("index.html", dist), "utf8");
const FORBIDDEN: [string, RegExp][] = [
  ["a script inside the page", /<script(?![^>]*\ssrc=)/i],
  ["a style inside the page", /<style|\sstyle=/i],
  ["an address that is its own file", /data:/i],
];
for (const [what, words] of FORBIDDEN) {
  if (words.test(page)) problems.push(`index.html has ${what}. The server's policy blocks that.`);
}

const server = readFileSync(new URL("../../server/src/api/web.rs", import.meta.url), "utf8");
const served = [...server.matchAll(/Some\("(\w+)"\) => "/g)].map(([, kind]) => kind);
const sizes: Record<string, { bytes: number; packed: number }> = {};
for (const name of readdirSync(new URL("assets/", dist))) {
  const kind = name.split(".").at(-1) ?? "";
  if (!served.includes(kind)) {
    problems.push(`The server does not know the kind of assets/${name}, and sends no page then.`);
  }
  const contents = readFileSync(new URL(`assets/${name}`, dist));
  if (kind === "css" && contents.includes("data:")) {
    problems.push(`assets/${name} has an address that is its own file. The policy blocks that.`);
  }
  const { bytes, packed } = sizes[kind] ?? { bytes: 0, packed: 0 };
  sizes[kind] = {
    bytes: bytes + contents.length,
    packed: packed + gzipSync(contents).length,
  };
}

for (const [kind, most] of Object.entries(MOST)) {
  const { bytes, packed } = sizes[kind] ?? { bytes: 0, packed: 0 };
  console.log(`${kind}: ${bytes} bytes, ${packed} with gzip. At most ${most}.`);
  if (bytes === 0) problems.push(`There is no ${kind}.`);
  if (bytes > most) problems.push(`The ${kind} has become too large.`);
}

for (const problem of problems) console.error(problem);
process.exitCode = problems.length === 0 ? 0 : 1;
