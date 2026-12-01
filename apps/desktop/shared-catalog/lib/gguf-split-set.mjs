// ONE LOGICAL GGUF WEIGHT STORED AS A llama.cpp SPLIT SET.
//
// `llama-gguf-split` writes `<stem>-00001-of-0000N.gguf` ... `<stem>-0000N-of-0000N.gguf`.
// Each part carries `split.no` / `split.count` in its own header and llama.cpp loads the whole
// set from the first part, so there is no separate index file. The set is ONE weight: every
// part is required, none can be served alone, and a set is complete only when every number
// 1..N is present exactly once with identical stem, total and zero padding.
//
// This module has no imports and never repairs or guesses a set: anything that is not exactly
// one complete split set (optionally alongside projectors, which the caller excludes) is
// reported as such and the caller refuses.

const SPLIT_PART = /^(.*)-(\d{5})-of-(\d{5})\.gguf$/i;
const PROJECTOR = /(?:^|[-._])mmproj(?:[-._]|$)/i;

function clean(value) {
  return String(value ?? "").trim();
}

function baseName(path) {
  return clean(path).split("/").at(-1) || "";
}

export function isGgufProjectorPath(path) {
  const name = baseName(path);
  return /\.gguf$/i.test(name) && PROJECTOR.test(name);
}

export function ggufSplitPart(path) {
  const value = clean(path);
  const match = SPLIT_PART.exec(value);
  if (!match || isGgufProjectorPath(value)) return null;
  return { path: value, stem: match[1], part: Number(match[2]), total: Number(match[3]) };
}

export function isGgufSplitPartPath(path) {
  return ggufSplitPart(path) !== null;
}

// Groups split parts by `<stem>-of-<total>`; non-split paths are ignored.
export function ggufSplitGroups(paths = []) {
  const groups = new Map();
  for (const path of paths) {
    const part = ggufSplitPart(typeof path === "string" ? path : path?.path);
    if (!part) continue;
    const key = `${part.stem}\u0000${part.total}`;
    if (!groups.has(key)) groups.set(key, { stem: part.stem, total: part.total, parts: [] });
    groups.get(key).parts.push(part);
  }
  return [...groups.values()].map((group) => {
    const numbers = new Set(group.parts.map((part) => part.part));
    const complete = group.total >= 2
      && group.parts.length === group.total
      && numbers.size === group.total
      && group.parts.every((part) => part.part >= 1 && part.part <= group.total);
    const paths = group.parts.map((part) => part.path).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    const missing = [];
    for (let n = 1; n <= group.total && missing.length < 8; n += 1) if (!numbers.has(n)) missing.push(n);
    return Object.freeze({
      stem: group.stem,
      total: group.total,
      complete,
      paths: Object.freeze(paths),
      // llama.cpp loads the set from part 1; it is the entry point, not the whole weight.
      entryPath: complete ? paths[0] : "",
      // The logical single-file name, used only to match a projector quant label.
      logicalPath: `${group.stem}.gguf`,
      missingParts: Object.freeze(missing),
    });
  }).sort((a, b) => (a.stem < b.stem ? -1 : a.stem > b.stem ? 1 : a.total - b.total));
}

// The GGUF model weights of a selection (projectors excluded) form exactly one complete split
// set, and nothing else. Returns the set or null; never throws.
export function exactGgufSplitSet(paths = []) {
  const weights = paths
    .map((path) => clean(typeof path === "string" ? path : path?.path))
    .filter((path) => /\.gguf$/i.test(path) && !isGgufProjectorPath(path));
  if (weights.length < 2) return null;
  if (weights.some((path) => !isGgufSplitPartPath(path))) return null;
  const groups = ggufSplitGroups(weights);
  if (groups.length !== 1 || !groups[0].complete || groups[0].paths.length !== weights.length) return null;
  return groups[0];
}
