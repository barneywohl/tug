// Reads the desktop lock registers into { ns, key, file, line, text } records.
// Shared by lint-locks.mjs (the em-dash normalization rule) and em-dash-locks.mjs
// (the list for Winner). A key's strings may span lines (`KEY: (x) =>\n  `…``);
// they belong to the last key seen inside the current `export const NS = {` block.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
export const APP = join(here, "..");
export const LOCK_FILES = ["src/lib/strings.ts", "src/lib/locks-w2w5.ts", "src/lib/locks-w3w4.ts"];

export function lockStrings(files = LOCK_FILES) {
  const out = [];
  for (const rel of files) {
    const lines = readFileSync(join(APP, rel), "utf8").split(/\r?\n/);
    let ns = "";
    let key = "";
    lines.forEach((raw, i) => {
      const nsm = raw.match(/^export const ([A-Z0-9_]+) = \{/);
      if (nsm) {
        ns = nsm[1];
        key = "";
        return;
      }
      if (/^\};?\s*$/.test(raw)) {
        ns = "";
        key = "";
        return;
      }
      const line = raw.replace(/(^|[^:])\/\/.*$/, "$1"); // strip trailing comments (keep URLs)
      const km = line.match(/^\s*([A-Z0-9_]+)\s*:/);
      if (km) key = km[1];
      const strings = [...line.matchAll(/"((?:[^"\\]|\\.)*)"|`((?:[^`\\]|\\.)*)`/g)].map((m) => m[1] ?? m[2] ?? "");
      for (const text of strings) out.push({ ns, key, file: rel, line: i + 1, text, raw });
    });
  }
  return out;
}

/** Lock keys ("NS.KEY") whose text contains an em dash (U+2014). */
export function emDashKeys(records = lockStrings()) {
  return [...new Set(records.filter((r) => r.ns && r.key && r.text.includes("—")).map((r) => `${r.ns}.${r.key}`))].sort();
}
