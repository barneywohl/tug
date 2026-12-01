// Standalone local-chat admission: a small GGUF with a valid hash is not enough.
// Draft/speculative sidecars, projectors, shards and mis-sized fragments must not
// be offered as a ready first local chat model when the flag is on.
import { isShardedWeightPath, isSideFile, downloadPath, downloadBytes } from "./default-download.mjs";
import { isGgufProjectorPath } from "./gguf-split-set.mjs";
import { runnableModelAdmissionEnabled } from "./runnable-model-admission-flag.mjs";

export const RUNNABLE_MODEL_ADMISSION_SCHEMA = "hugging-bay.runnable-model-admission.v1";

const GB = 1e9;
const MIN_BYTES_PER_PARAM = 0.1;
const SHA256_HEX = /^[a-f0-9]{64}$/i;

// Filename / repo tokens that name a non-standalone artifact class (not the sole gate).
const DRAFT_SIDECAR_TOKEN =
  /(?:^|[\s/_.-])(?:draft(?:er)?|draft-model|mtp-sidecar|dflash\d*|eagle\d*|speculative)(?:$|[\s/_.-])/i;
const AUXILIARY_WEIGHT_TOKEN =
  /(?:^|[/_.-])(?:mmproj|mm_proj|mmprojector|projector|adapter|lora|imatrix|vocoder|codec|whisper|tokenizer|vocab)(?:[/_.-]|$)/i;

const AUXILIARY_ARCHITECTURE =
  /(?:^|[\s_-])(?:mtp|draft|eagle|dflash)(?:$|[\s_-])|MTP(?:For|Model|$)|Draft(?:For|Model|$)/i;

export function declaredParamsBillion(candidate = {}) {
  const haystack = `${candidate.repo || candidate.repoId || ""} ${candidate.path || candidate.filePath || ""}`;
  let max = 0;
  for (const m of haystack.matchAll(/(\d+(?:\.\d+)?)\s*b\b/gi)) {
    const v = Number(m[1]);
    if (Number.isFinite(v) && v > max) max = v;
  }
  return max;
}

export function paramByteImplausible(candidate = {}) {
  const paramsB = declaredParamsBillion(candidate);
  const bytes = Number(candidate.sizeBytes ?? candidate.bytes ?? downloadBytes(candidate));
  if (!(paramsB > 0) || !(bytes > 0)) return false;
  return bytes < paramsB * GB * MIN_BYTES_PER_PARAM;
}

function normalizePath(candidate) {
  return String(candidate.path || candidate.filePath || downloadPath(candidate) || "");
}

function haystack(candidate) {
  const repo = String(candidate.repo || candidate.repoId || "");
  const path = normalizePath(candidate);
  const tags = Array.isArray(candidate.tags) ? candidate.tags.join(" ") : "";
  const pipeline = String(candidate.pipelineTag || candidate.pipeline_tag || candidate.task || "");
  const architecture = String(candidate.architecture || candidate.template?.architecture || "");
  return `${repo} ${path} ${tags} ${pipeline} ${architecture}`.toLowerCase();
}

/**
 * @returns {{ admitted: true } | { admitted: false, reason: string, state: "unsupported" | "unknown" }}
 */
export function evaluateStandaloneLocalChatAdmission(candidate = {}) {
  const path = normalizePath(candidate);
  if (!path) {
    return { admitted: false, reason: "path-missing", state: "unknown" };
  }
  if (!/\.gguf$/i.test(path)) {
    return { admitted: false, reason: "not-gguf", state: "unsupported" };
  }
  if (isSideFile(path) || isGgufProjectorPath(path) || AUXILIARY_WEIGHT_TOKEN.test(path)) {
    return { admitted: false, reason: "auxiliary-weight", state: "unsupported" };
  }
  if (isShardedWeightPath(path)) {
    return { admitted: false, reason: "sharded-weight", state: "unsupported" };
  }
  const text = haystack(candidate);
  if (DRAFT_SIDECAR_TOKEN.test(text)) {
    return { admitted: false, reason: "draft-sidecar", state: "unsupported" };
  }
  const architecture = String(candidate.architecture || candidate.template?.architecture || "");
  if (architecture && AUXILIARY_ARCHITECTURE.test(architecture)) {
    return { admitted: false, reason: "architecture-auxiliary", state: "unsupported" };
  }
  if (paramByteImplausible(candidate)) {
    return { admitted: false, reason: "param-size-implausible", state: "unsupported" };
  }
  const sha = String(candidate.sha256 || "").replace(/^sha256:/i, "").toLowerCase();
  if (sha && !SHA256_HEX.test(sha)) {
    return { admitted: false, reason: "digest-invalid", state: "unknown" };
  }
  return { admitted: true };
}

export function admitsStandaloneLocalChat(candidate, env = process.env) {
  if (!candidate || !runnableModelAdmissionEnabled(env)) return true;
  return evaluateStandaloneLocalChatAdmission(candidate).admitted;
}

/** Filter inventory rows before default-download selection when the flag is on. */
export function filterRunnableStandaloneWeights(files = [], ctx = {}, env = process.env) {
  if (!runnableModelAdmissionEnabled(env)) return files;
  return files.filter((file) => evaluateStandaloneLocalChatAdmission({ ...ctx, ...file, path: downloadPath(file) }).admitted);
}

export function filterSampleFilesForAdmission(files = [], ctx = {}, env = process.env) {
  if (!runnableModelAdmissionEnabled(env)) return files;
  return files.filter((file) => evaluateStandaloneLocalChatAdmission({ ...ctx, ...file }).admitted);
}
