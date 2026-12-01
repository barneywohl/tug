/**
 * Moves 19 + 20 (d-library): plain file words, a clear memory fit, and an
 * honest path for models that can't be downloaded here right now.
 *
 * - `plainFile` turns "Qwen3-8B-Q4_K_M.gguf" into "Balanced quality" so people
 *   never have to decode quant names. The exact file name stays one tap away.
 * - `memoryFit` reads the ONE core fit (`fit.rs` via `fitOf`) and words it as
 *   "Needs about 6 GB · this Mac has 16 GB". It never computes its own verdict.
 * - `projectArtifactAccess` reads the server's artifact facts: a model is only
 *   called gated when the server says `upstream.gated` / `gateStatus: "gated"`.
 *   Hugging Bay never bypasses a gate; it only points to the maker's page.
 * - `openAlternative` names the closest open model that runs now: a ready,
 *   fitting chat model from the same list, else a bundled file with a pinned
 *   SHA-256. Showing it downloads nothing; the normal checks run on tap.
 */
import { readinessOf, type Program } from "./bridge";
import { fitOf, type Fit } from "./fit";
import { bundledPickFor, type BundledModel } from "../home/bundled-models";

const GiB = 1024 ** 3;

/** Quant level → plain quality words. Unknown levels say nothing rather than guess. */
const QUALITY: [RegExp, string][] = [
  [/(^|[^a-z0-9])(f32|fp32)([^a-z0-9]|$)/i, "Full quality, very large"],
  [/(^|[^a-z0-9])(f16|fp16|bf16)([^a-z0-9]|$)/i, "Full quality, large"],
  [/(^|[^a-z0-9])q8_0([^a-z0-9]|$)/i, "Highest quality"],
  [/(^|[^a-z0-9])q6_k/i, "High quality"],
  [/(^|[^a-z0-9])q5_k/i, "High quality, a bit smaller"],
  [/(^|[^a-z0-9])(q4_k|iq4_|q4_0|q4_1)/i, "Balanced quality"],
  [/(^|[^a-z0-9])(q3_k|iq3_)/i, "Smaller, lower quality"],
  [/(^|[^a-z0-9])(q2_k|iq2_|iq1_)/i, "Smallest, lowest quality"],
];

export function qualityWords(fileName: string | null | undefined): string | null {
  const name = (fileName ?? "").split("/").pop() ?? "";
  if (!name) return null;
  for (const [re, words] of QUALITY) if (re.test(name)) return words;
  return null;
}

/** "Balanced quality · 5 GB" from the exact file. No file, no claim. */
export function plainFile(fileName: string | null | undefined, sizeLabel: string | null | undefined): string | null {
  const quality = qualityWords(fileName);
  const parts = [quality, sizeLabel || null].filter(Boolean);
  return parts.length ? parts.join(" · ") : null;
}

export type MemoryFit = {
  /** 0..1 share of this computer's memory the model needs (capped at 1 for the bar). */
  share: number | null;
  line: string;
  tone: "ok" | "tight" | "over" | "unknown";
};

/** Memory words from the core fit. Memory figures are binary GiB, like the OS reports. */
export function memoryFit(row: { fit?: Fit | null } | null | undefined, machine: string): MemoryFit {
  const fit = fitOf(row);
  const have = fit.machineBytes > 0 ? Math.round(fit.machineBytes / GiB) : 0;
  const needs = fit.needsBytes && fit.needsBytes > 0 ? Math.max(1, Math.round(fit.needsBytes / GiB)) : 0;
  if (!needs || !have || fit.class === "unknown") {
    return { share: null, line: needs ? `Needs about ${needs} GB of memory` : "Memory need not known yet", tone: "unknown" };
  }
  const share = Math.min(1, fit.needsBytes! / fit.machineBytes);
  const tone = fit.class === "fits" ? "ok" : fit.class === "tooBig" ? "over" : "tight";
  return { share, line: `Needs about ${needs} GB · this ${machine} has ${have} GB`, tone };
}

export type ArtifactAccess = {
  /** true only when the server says the maker requires approval. null = not known. */
  gated: boolean | null;
  /** The maker's page, where access is requested. Never a download link. */
  upstreamUrl: string | null;
  license: string | null;
  /** Where the model lives upstream ("huggingface", ...); null = not known. */
  provider?: string | null;
  /** The upstream repo id ("meta-llama/Llama-3.2-1B"), for the maker's name. */
  repoId?: string | null;
};

const httpsUrl = (v: unknown) => (typeof v === "string" && /^https:\/\//i.test(v) ? v : null);
const text = (v: unknown) => (typeof v === "string" && v ? v : null);

/** Project `/api/v1/artifacts/{id}` (or the native projection) down to the access facts. */
export function projectArtifactAccess(json: unknown): ArtifactAccess {
  const o = (json && typeof json === "object" ? json : {}) as Record<string, any>;
  const a = (o.artifact && typeof o.artifact === "object" ? o.artifact : o) as Record<string, any>;
  const upstream = (a.upstream ?? o.upstream ?? {}) as Record<string, any>;
  const status = text(a.gateStatus) ?? text(o.gateStatus);
  const flag = upstream.gated;
  const gated = flag === true || flag === "manual" || flag === "auto" || status === "gated" ? true
    : flag === false || status === "public" || status === "ungated" || status === "public-ungated" ? false : null;
  return {
    gated,
    upstreamUrl: httpsUrl(upstream.repoUrl) ?? httpsUrl(a.upstreamUrl) ?? httpsUrl(a.sourceUrl) ?? httpsUrl(o.sourceUrl),
    license: text(a.license),
    provider: text(upstream.provider),
    repoId: text(upstream.repoId),
  };
}

/** "meta-llama/Llama-3.2-1B" → "meta-llama". The maker's name, as written upstream. */
export function makerOf(repo: string | null | undefined): string {
  return (repo ?? "").split("/")[0] || "the maker";
}

/** One file, not a split set ("-00001-of-00003.gguf"). */
export function singleGguf(fileName: string | null | undefined): boolean {
  return !!fileName && /\.gguf$/i.test(fileName) && !/-\d{5}-of-\d{5}\.gguf$/i.test(fileName);
}

/** Leading name of a repo ("Qwen2.5-1.5B-Instruct-GGUF" → "qwen"), used to find siblings. */
export function modelFamily(repo: string): string {
  const name = (repo.split("/").pop() ?? repo).toLowerCase();
  return /^[a-z]+/.exec(name)?.[0] ?? name;
}

export type OpenAlternative =
  | { kind: "catalog"; program: Program }
  | { kind: "bundled"; model: BundledModel };

const isTextChat = (p: Program) => /text-generation|conversational/i.test(p.task ?? "");

/** A license the catalog actually names (not "unknown" / "No license listed"). */
const namedLicense = (p: Program) => {
  const label = (p.licenseLabel || p.license || "").toLowerCase();
  return !!label && !/unknown|no license|not listed|^(license: )?other$/.test(label);
};

/**
 * The closest open model that runs here now. A catalog row qualifies only when
 * it is the same family, download ready, fits this computer (core fit) and
 * names its license; the largest such row wins. Otherwise the bundled
 * everyday file for this memory (Apache 2.0, pinned SHA-256).
 */
export function openAlternative(program: Pick<Program, "id" | "repo">, programs: Program[], memoryBytes: number): OpenAlternative {
  const family = modelFamily(program.repo);
  const same = programs.filter((q) => q.id !== program.id && modelFamily(q.repo) === family && fitOf(q).class === "fits"
    && readinessOf(q) === "ready" && isTextChat(q) && namedLicense(q))
    .sort((a, b) => (b.fileSizeBytes ?? 0) - (a.fileSizeBytes ?? 0))[0];
  if (same) return { kind: "catalog", program: same };
  return { kind: "bundled", model: bundledPickFor(memoryBytes) };
}
