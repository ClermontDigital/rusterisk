// What "npm run build" made: whether the server can send it, whether a browser takes it under the
// policy that the server sends, and whether it is still small. To run after the build.

import { readdirSync, readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

/**
 * Bytes, a little above what it is today. "js" is what every page begins with, and "later" counts
 * for each script that comes after it. README.md says what to do when something reaches its limit.
 */
const MOST = { js: 270_000, later: 100_000, css: 15_000, woff2: 90_000 };
const DEPENDENCIES = ["react", "react-dom", "uqr"];

const dist = new URL("../dist/", import.meta.url);
const problems: string[] = [];

const OWN_FILE: [string, RegExp] = ["an address that is its own file", /data:/i];
// With "//" or "/\" it is one of another site, and without "/" it changes with the page.
const NOT_HERE = 'an address that does not begin with one "/"';
const IN_PAGE: [string, RegExp][] = [
  ["a script inside the page", /<script(?![^>]*\ssrc=)/i],
  ["a style inside the page", /<style|\sstyle=/i],
  OWN_FILE,
  [NOT_HERE, /\s(src|href)\s*=(?!\s*["']?\/(?![/\\]))/i],
];
const IN_STYLES: [string, RegExp][] = [
  OWN_FILE,
  [NOT_HERE, /url\((?!\s*["']?\/(?![/\\]))/i],
  [NOT_HERE, /@import(?!\s*(url\(\s*)?["']?\/(?![/\\]))/i],
];
function look(name: string, text: string, forbidden: [string, RegExp][]): void {
  for (const [what, words] of forbidden) {
    if (words.test(text)) problems.push(`${name} has ${what}. It would not work on the server.`);
  }
}

const page = readFileSync(new URL("index.html", dist), "utf8");
look("index.html", page, IN_PAGE);

const { dependencies } = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
);
if (Object.keys(dependencies).join() !== DEPENDENCIES.join()) {
  problems.push(`package.json may name only ${DEPENDENCIES.join(", ")} as "dependencies".`);
}

const server = readFileSync(new URL("../../server/src/api/web.rs", import.meta.url), "utf8");
const served = [...server.matchAll(/Some\("(\w+)"\) => "/g)].map(([, kind]) => kind);
/** Those that are named in the page are one, because it needs them all. */
const sizes = new Map<string, { bytes: number; packed: number; most: number }>();
for (const kind of ["js", "css", "woff2"] as const) {
  sizes.set(kind, { bytes: 0, packed: 0, most: MOST[kind] });
}
for (const name of readdirSync(new URL("assets/", dist))) {
  const kind = name.split(".").at(-1) ?? "";
  if (!served.includes(kind)) {
    problems.push(`The server does not know the kind of assets/${name}, and sends no page then.`);
  }
  const contents = readFileSync(new URL(`assets/${name}`, dist));
  if (kind === "css") look(`assets/${name}`, contents.toString(), IN_STYLES);
  const isLater = kind === "js" && !page.includes(`/assets/${name}"`);
  const part = isLater ? name : kind;
  const { bytes, packed, most } = sizes.get(part) ?? { bytes: 0, packed: 0, most: MOST.later };
  sizes.set(part, {
    bytes: bytes + contents.length,
    packed: packed + gzipSync(contents).length,
    most,
  });
}

for (const [part, { bytes, packed, most }] of sizes) {
  console.log(`${part}: ${bytes} bytes, ${packed} with gzip. At most ${most}.`);
  if (bytes === 0) problems.push(`There is no ${part}.`);
  if (bytes > most) problems.push(`${part} has become too large. README.md says what to do then.`);
}

for (const problem of problems) console.error(problem);
process.exitCode = problems.length === 0 ? 0 : 1;
