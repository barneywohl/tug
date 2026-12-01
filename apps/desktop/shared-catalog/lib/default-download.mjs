// File selection only. Callers pass their already-authorized hosted inventory;
// this module never authorizes bytes or constructs a download URL.
import { annotateFileWeightSafety, weightFormatSafetyRankPenalty } from "./model-weight-safety.mjs";
import { filterRunnableStandaloneWeights } from "./runnable-model-admission.mjs";

export const MIN_WEIGHT_BYTES = 1_000_000;
export const WEIGHTS_NOT_HOSTED = "Weights not hosted yet";
export const NOT_SINGLE_FILE = "Not a single file";
export const downloadPath = (file = {}) => String(file.path || file.filePath || file.name || "");
export const downloadBytes = (file = {}) => Number(file.storageSizeBytes ?? file.sizeBytes ?? file.bytes ?? 0);

export function isSideFile(path = "") {
  const clean = String(path).toLowerCase();
  const base = clean.split("/").pop();
  return /(^|\/)\d+_[^/]+\//.test(clean)
    || /(^|[._-])(config|tokenizer|vocab|merges|readme|license|licence|notice|training_args|optimizer|scheduler|adapter|colbert_linear|sparse_linear|projection|projector|mmproj)([._-]|$)/.test(base)
    || base.startsWith(".")
    || /\.(json|txt|md|yaml|yml|model|spm)$/.test(base);
}

export function isModelWeightPath(path = "") {
  return !isSideFile(path) && /\.(gguf|safetensors|onnx|bin|pt)$/i.test(path);
}
export function isModelWeight(file = {}) {
  return isModelWeightPath(downloadPath(file)) && Number.isFinite(downloadBytes(file)) && downloadBytes(file) >= MIN_WEIGHT_BYTES;
}

// No single-click set downloader/dependency proof is supplied by this contract.
// Even a full list of numbered parts is not a proven runnable model package.
const shard = /(?:^|[._-])(?:shard[._-]?)?\d+[._-]?of[._-]?\d+\.(gguf|safetensors|bin|pt)$/i;
export function isShardedWeightPath(path = "") {
  return isModelWeightPath(path) && shard.test(String(path));
}
export function hasShardedWeights(files = []) {
  return files.some(file => isModelWeight(file) && isShardedWeightPath(downloadPath(file)));
}
function largestWeightBytes(files) {
  let largest = 0;
  const sets = new Map();
  for (const file of files.filter(isModelWeight)) {
    const path = downloadPath(file);
    largest = Math.max(largest, downloadBytes(file));
    if (isShardedWeightPath(path)) {
      const key = path.replace(shard, '.$1');
      const parts = sets.get(key) || new Map();
      parts.set(path, downloadBytes(file));
      sets.set(key, parts);
    }
  }
  for (const parts of sets.values()) largest = Math.max(largest, [...parts.values()].reduce((a, b) => a + b, 0));
  return largest;
}
function rank(group) {
  if (group.format === "gguf") {
    const path = downloadPath(group.primary);
    return /[._-]q4_k_m\b/i.test(path) ? 0 : /[._-]q5_k_m\b/i.test(path) ? 1 : /[._-]q4(?:[._-]|\b)/i.test(path) ? 2 : /[._-]q8_0\b/i.test(path) ? 3 : 4;
  }
  if (group.format === "safetensors") {
    const precision = group.files.map(f => `${downloadPath(f)} ${f.dtype || f.precision || ""}`).join(" ");
    return /fp16|bf16|float16|bfloat16/i.test(precision) ? 5 : /fp32|float32/i.test(precision) ? 7 : 6;
  }
  return group.format === "onnx" ? 8 : 9;
}
function groupOf(files, format) {
  return { primary: files[0], files, format, fileCount: files.length,
    sizeBytes: files.reduce((n, file) => n + downloadBytes(file), 0) };
}

export function weightDownloadGroups(files = []) {
  const inventory = Array.isArray(files) ? files : [];
  const weights = inventory.filter(isModelWeight);
  const groups = [];
  for (const file of weights) {
    const path = downloadPath(file);
    if (isShardedWeightPath(path)) continue;
    const format = path.split(".").pop().toLowerCase();
    if (format === "onnx") {
      const data = inventory.find(f => downloadPath(f) === `${path}_data`);
      // A recorded external-data dependency must be present and large enough.
      // Orphan .onnx_data files and sub-MB ONNX stubs are never candidates.
      if (data && (!Number.isFinite(downloadBytes(data)) || downloadBytes(data) < MIN_WEIGHT_BYTES)) continue;
      if ((file.externalDataRequired === true || file.onnxDataRequired === true) && !data) continue;
      groups.push(groupOf(data ? [file, data] : [file], format));
    } else {
      groups.push(groupOf([file], format));
    }
  }
  return groups;
}

/** A person's explicit choice wins; catalog/fit hints are not personal choices. */
export function selectDefaultDownload(files = [], { selectedPath = "", inventory = files, repo = "", env = process.env } = {}) {
  const admitted = filterRunnableStandaloneWeights(files, { repo }, env);
  const paths = new Set(inventory.map(downloadPath));
  const groups = weightDownloadGroups(admitted.map(file => /\.onnx$/i.test(downloadPath(file)) && paths.has(`${downloadPath(file)}_data`)
    ? { ...file, externalDataRequired: true } : file));
  const ownChoice = groups.find(group => selectedPath && group.files.some(f => downloadPath(f) === selectedPath));
  if (ownChoice) return ownChoice;
  // A small projection can have a weight extension; compare against the full
  // inventory, including weights that currently lack download authorization.
  const largestWeight = largestWeightBytes(inventory);
  return groups.filter(group => group.sizeBytes >= largestWeight * 0.05).sort((a, b) => rank(a) - rank(b)
    || weightFormatSafetyRankPenalty(downloadPath(a.primary)) - weightFormatSafetyRankPenalty(downloadPath(b.primary))
    || (rank(a) === 2 ? a.sizeBytes - b.sizeBytes : 0)
    || Number(downloadPath(a.primary).includes("/")) - Number(downloadPath(b.primary).includes("/"))
    || b.sizeBytes - a.sizeBytes
    || downloadPath(a.primary).localeCompare(downloadPath(b.primary)))[0] || null;
}

export function defaultDownloadSize(bytes) {
  const n = Number(bytes);
  if (!Number.isFinite(n) || n < 1_000_000) return "";
  return n >= 1e9 ? `${Number((n / 1e9).toFixed(2))} GB` : `${Number((n / 1e6).toFixed(n >= 1e7 ? 0 : 2))} MB`;
}

export function defaultDownloadLabel(sizeLabel, fileCount = 1) {
  return `Download · ${sizeLabel || "Size unknown"} (${fileCount} ${fileCount === 1 ? "file" : "files"})`;
}

/** Marks the selected complete set; stale URLs never make a row recommended. */
export function markDefaultDownloadFiles(files = []) {
  const selection = selectDefaultDownload(files.filter(f => Boolean(f.downloadUrl)
    && ![f.stale, f.degraded, f.unconfirmed].includes(true)
    && ![f.downloadReady, f.obtainReady].includes(false)
    && [f.serveVerdict, f.serve?.state, f.serveDecision?.state, f.readiness].every(state =>
      state == null || String(state).toUpperCase() === 'READY')), { inventory: files });
  const defaults = new Set((selection?.files || []).map(downloadPath));
  const largestWeight = largestWeightBytes(files);
  const weights = new Set(weightDownloadGroups(files).filter(g => g.sizeBytes >= largestWeight * 0.05).flatMap(g => g.files.map(downloadPath)));
  for (const file of files) if (isModelWeight(file) && isShardedWeightPath(downloadPath(file))) weights.add(downloadPath(file));
  return { selection, files: files.map(file => annotateFileWeightSafety({ ...file,
    role: weights.has(downloadPath(file)) ? "weight" : "support",
    default: defaults.has(downloadPath(file)), recommended: defaults.has(downloadPath(file)),
  })) };
}
