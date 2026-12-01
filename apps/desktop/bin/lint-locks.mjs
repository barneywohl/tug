#!/usr/bin/env node
// Verbatim-law + honesty lint for the desktop copy locks (handoff §2.2, §2.3,
// §4.5). Exit 1 on any finding.
//   1. No ASCII apostrophe inside a lock string (must be ’ U+2019).
//   2. The word "pirate" never appears in any lock string.
//   3. No nothing/never/ever absolutes on the gate-closed privacy strings
//      (PRIV_* keys) — the F10-5 lint.
//   4. No ASCII "..." (must be … U+2026) and no " - " hyphen-as-dash in locks.
//   6. No NEW em dash (founder no-em-dash rule); legacy locks may keep theirs
//      until Winner re-locks them to a period or semicolon (bin/em-dash-legacy-locks.json).
//   All three registers are swept: strings.ts, locks-w2w5.ts, locks-w3w4.ts.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join, relative } from "node:path";
import { lockStrings } from "./lock-strings.mjs";
import { stripBoundShortcutHints } from "./bound-shortcut-hints.mjs";

const here = dirname(fileURLToPath(import.meta.url));
let bad = 0;
const report = (file, line, msg, text) => {
  bad++;
  console.error(`${file}:${line}: ${msg}\n    ${text.trim().slice(0, 140)}`);
};

// 6. Founder no-em-dash rule (2026-09-29/30): a lock is normalized by turning its
//    em dash into a period or a semicolon (Winner re-locks, flagged per string).
//    Keys that carried an em dash before the rule are listed in
//    bin/em-dash-legacy-locks.json and MAY keep it until re-locked; a normalized
//    one (period / semicolon) passes. Any other key must never carry one.
const LEGACY_EM_DASH = new Set(JSON.parse(readFileSync(join(here, "em-dash-legacy-locks.json"), "utf8")).keys);

for (const { ns, key, file, line, text: s, raw } of lockStrings()) {
  if (s.includes("'")) report(file, line, "ASCII apostrophe in lock string (use ’)", raw);
  if (/pirate/i.test(s)) report(file, line, '"pirate" never appears in UI copy', raw);
  if (s.includes("...")) report(file, line, "ASCII ellipsis (use …)", raw);
  if (/\s-\s/.test(s)) report(file, line, "hyphen used as a dash (no-em-dash rule: use a period or a semicolon)", raw);
  if (s.includes("\u2014") && !(ns && key && LEGACY_EM_DASH.has(`${ns}.${key}`))) {
    report(file, line, `em dash in ${ns}.${key || "?"}: new copy never carries one (use a period or a semicolon)`, raw);
  }
  if (key.startsWith("PRIV_") && key !== "PRIV_NO_SESSION" && /\b(nothing|never|ever)\b/i.test(s)) {
    report(file, line, "nothing/never/ever on a gate-closed privacy string (F10-5 lint)", raw);
  }
}

// 5. Convergence kills stay dead (DESKTOP_V1_CONVERGENCE_DOC §6.1) + R-7 glyph law:
//    no shortcut glyph / keycap / key-combo hint anywhere in the UI source
//    without an implementation binding. Registry-derived palette hints are
//    narrowly recognized; raw hints remain rejected. Comments are
//    stripped first; review-only files are still UI and are swept too.
import { readdirSync, statSync } from "node:fs";
const KILLED = [
  [/Built on Jan|modified fork of Jan|Menlo Research/, "L-W5-28/29 Jan lineage (killed — W1-ABOUT-2)"],
  [/Install it for me/, "L-W5-13 install option (removed until the signed updater ships)"],
  [/What this app sends: nothing|Everything you do stays on this machine/, "L-W5-20/21 (retired)"],
  [/your words, our chip/, "I2-G1A kill"],
  [/Your chats are safe/, "C-C1/C-A3b: never \"safe\" for chat persistence (W5-OOM)"],
  [/"Update now"|Restart now/, "F9 install-flow buttons (dormant until the signed updater)"],
  [/Send feedback/, "R-3 feedback row (held)"],
  [/Mara Chen/, "acct-signedin placeholder"],
  // BIG HELP §C kills (BIG_HELP_LOCKS_DELTA 2026-09-27)
  [/How will I know it’s checked/, "BHD-DESK-N-SWAP: renamed door lost on Jev (57.9 vs 71.9)"],
  [/Notifications are paused/, "D2-B3 parked card (superseded by BHD-DESK-N1)"],
  [/We’ll tell you when it’s ready/, "BHD-DESK-LW-1 (b): notify promise while parked"],
  [/If you tap one|Tap one to start/, "BHD-DESK-WQ5-1 killed variants (c)/(e)"],
];
const GLYPHS = /[⌘⌃⌥⇧⌫⏎↩⇥⎋]|<kbd|\b(?:Cmd|Ctrl|Command|Option)\s*\+|keyboard shortcut/;
function walk(dir, out = []) {
  for (const n of readdirSync(dir)) {
    const p = join(dir, n);
    // The phone application has separate copy locks. Desktop convergence
    // vetoes must not reject its parked notification and feedback screens.
    if (statSync(p).isDirectory() && n === "phone") continue;
    if (statSync(p).isDirectory()) walk(p, out);
    else if (/\.(tsx?|css)$/.test(n) && !/\.test\.tsx?$/.test(n)) out.push(p);
  }
  return out;
}
for (const file of walk(join(here, "..", "src"))) {
  const src = readFileSync(file, "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "))
    .split(/\r?\n/)
    .map((l) => l.replace(/(^|[^:])\/\/.*$/, "$1"));
  src.forEach((line, i) => {
    for (const [re, why] of KILLED) if (re.test(line)) report(file, i + 1, `killed string: ${why}`, line);
    const hintSource = stripBoundShortcutHints(relative(join(here, "..", "src"), file).replace(/\\/g, "/"), line);
    if (GLYPHS.test(hintSource)) report(file, i + 1, "shortcut glyph / key hint without a locked binding (R-7)", line);
  });
}

if (bad) {
  console.error(`\nlint-locks: ${bad} finding(s).`);
  process.exit(1);
}
console.log("lint-locks: OK");
