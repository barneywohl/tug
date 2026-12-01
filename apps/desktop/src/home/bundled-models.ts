/**
 * Known-good models shipped inside the app as static data, so the home page
 * never opens on an empty list or an error while the live catalog is slow or
 * restarting. Every entry pins one exact GGUF file: repo, revision, path,
 * size in bytes and SHA-256, copied from the Hugging Face LFS metadata on
 * 2026-10-27. Showing one of these downloads nothing; the person's click
 * opens the normal exact-file checks (identity, size, SHA-256, memory fit,
 * chat support) before any byte moves.
 */
import { modelCapability } from "./model-capability";
import type { ChatTarget } from "../w1/ChatHandoff";

export type BundledModel = {
  /** Hugging Bay id (hf-model-owner-name), same rule as the catalog. */
  id: string;
  repo: string;
  revision: string;
  file: string;
  sizeBytes: number;
  sha256: string;
  label: string;
  /** One plain sentence for the shelf card. */
  note: string;
  task: "chat" | "code";
  license: string;
};

export const hbModelId = (repo: string) => `hf-model-${repo.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "")}`;

const m = (repo: string, revision: string, file: string, sizeBytes: number, sha256: string, label: string, note: string, task: "chat" | "code" = "chat"): BundledModel =>
  ({ id: hbModelId(repo), repo, revision, file, sizeBytes, sha256, label, note, task, license: "apache-2.0" });

export const QWEN3_0_6B = m("lmstudio-community/Qwen3-0.6B-GGUF", "3334d820ab76652cf6e242d7c6302b10f0951f23", "Qwen3-0.6B-Q4_K_M.gguf",
  484219808, "cd47557a67d7e8f2891d98b5e1dbf2988544569fdf4f1bdb30e92b71aa61b548", "Qwen 3 · 0.6B", "A very small download for quick everyday questions.");
export const QWEN3_1_7B = m("lmstudio-community/Qwen3-1.7B-GGUF", "e5e31bf4d96de5da2ce124fa86673f0be7c82346", "Qwen3-1.7B-Q4_K_M.gguf",
  1282439328, "e0801cbda7e2f3fd00bea4d73b53b422b14b13aa130e778f6414b6b641920b7e", "Qwen 3 · 1.7B", "Small and quick, for chat and short writing.");
export const QWEN3_4B = m("lmstudio-community/Qwen3-4B-GGUF", "aaffcf9c16d545f8a889846b98676ddf359aa9e9", "Qwen3-4B-Q4_K_M.gguf",
  2497280704, "d0c2ac093a77c402f2ddc23a64f68b7c70cfef151899b33e3a6066247104ced3", "Qwen 3 · 4B", "A good everyday model for chat, writing and questions.");
/** Exact Q4 pin from Hugging Face LFS metadata, verified 14 Nov 2026. */
export const QWEN35_4B = m("unsloth/Qwen3.5-4B-GGUF", "e87f176479d0855a907a41277aca2f8ee7a09523", "Qwen3.5-4B-Q4_K_M.gguf",
  2740937888, "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4", "Qwen3.5 4B", "For everyday questions and short writing.");
/** First-download pin, verified against the hosted file on 14 Nov 2026.
 * Qualified with Tug's native text engine separately from catalog run plans.
 */
export const QWEN35_9B = m("unsloth/Qwen3.5-9B-GGUF", "3885219b6810b007914f3a7950a8d1b469d598a5", "Qwen3.5-9B-Q5_K_M.gguf",
  6577841376, "dc2a39aef291f91a9116ad214058da0d86eb648743a124bd8c333787c4b9c91c", "Qwen3.5 9B", "For everyday questions, writing and code.");
/** Exact pin from the HP measurement receipt, 15 Nov 2026. */
export const GEMMA4_E4B = m("unsloth/gemma-4-E4B-it-GGUF", "bfc15c382204943c3a8fff0c750b94ae2364d7a3", "gemma-4-E4B-it-Q4_K_M.gguf",
  4977171584, "85a896a047553e842f25297ee5b031d64ff30147d9c4af17b1e4b394cd1fab87", "Gemma 4 E4B", "For everyday questions and writing.");
/** Exact live catalog identity, 16 Nov 2026. Task admission lives in model-capability.ts. */
export const PHI4_MINI = { ...m("bartowski/microsoft_Phi-4-mini-instruct-GGUF", "7ff82c2aaa4dde30121698a973765f39be5288c0", "microsoft_Phi-4-mini-instruct-Q4_K_M.gguf",
  2491874688, "01999f17c39cc3074afae5e9c539bc82d45f2dd7faa3917c66cbef76fce8c0c2", "Phi-4 mini", "For short writing and small tools."), license: "mit" };
export const QWEN3_8B = m("lmstudio-community/Qwen3-8B-GGUF", "07ebe812301319d9947477e3a94ab8aa587bb3af", "Qwen3-8B-Q4_K_M.gguf",
  5027783968, "a7676d257b10f3ce23aedba45e64ba61a5aa295f0009d87c5627f6c026a8f35f", "Qwen 3 · 8B", "An everyday model for chat, writing and help.");
export const QWEN3_14B = m("lmstudio-community/Qwen3-14B-GGUF", "0e50c01ee999871cc2b0021a02bbd9ee3379507a", "Qwen3-14B-Q4_K_M.gguf",
  9001753376, "712c0791d5124d3dd6d1e4968de1201207afeae49c6e10fbeb9c58fe00c58555", "Qwen 3 · 14B", "A bigger model for longer, more careful answers.");
export const QWEN25_CODER_7B = m("lmstudio-community/Qwen2.5-Coder-7B-Instruct-GGUF", "ba62cce5619ff5abbe5eceefab7caa4b11c267bd", "Qwen2.5-Coder-7B-Instruct-Q4_K_M.gguf",
  4683074048, "7ec3d5cfd560c5eac34e6c377c0bbc2bda389b282dca2b28bc31e621d26929a7", "Qwen 2.5 Coder · 7B", "Made for writing and explaining code.", "code");

/** The starter shelf, smallest first. */
export const BUNDLED_SHELF: readonly BundledModel[] = [QWEN3_0_6B, QWEN3_1_7B, QWEN3_4B, QWEN25_CODER_7B, QWEN3_8B, QWEN3_14B];

/** One everyday pick per memory tier (GB as the machine reports it, rounded). */
export const BUNDLED_TIERS: readonly { minGb: number; tier: string; model: BundledModel }[] = [
  // Reported GiB may be below the nominal RAM class because firmware reserves
  // memory. These classify defaults; exact file checks still use raw bytes.
  { minGb: 28, tier: "32 GB or more", model: QWEN3_14B },
  { minGb: 21, tier: "24 to 31 GB", model: QWEN3_8B },
  { minGb: 7, tier: "8 to 23 GB", model: QWEN3_4B },
  { minGb: 0, tier: "under 8 GB", model: QWEN3_1_7B },
];

const GiB = 1024 ** 3;
export const memoryGb = (bytes: number | null | undefined) => (bytes && Number.isFinite(bytes) && bytes > 0 ? Math.round(bytes / GiB) : 0);

/** The bundled everyday pick for this much memory. Unknown memory gets the smallest. */
export function bundledPickFor(memoryBytes: number | null | undefined): BundledModel {
  const gb = memoryGb(memoryBytes);
  return (BUNDLED_TIERS.find((t) => gb >= t.minGb) ?? BUNDLED_TIERS[BUNDLED_TIERS.length - 1]).model;
}

/**
 * Founder decision (12 Nov 2026): 16 GB machines default to Qwen3 4B. Linux and Windows report a 16 GB machine
 * as 14 to 15 GiB (firmware and integrated graphics keep some), so the 16 GB class starts at 14 here.
 */
export const SIXTEEN_GB_CLASS_MIN = 14;
/** Writing picks used by catalog setup until newer files have catalog run plans. */
export const bundledWritingPickFor = (memoryBytes: number) => memoryGb(memoryBytes) >= SIXTEEN_GB_CLASS_MIN ? QWEN3_4B : QWEN3_1_7B;
/** A task-qualified exact-file candidate for Discover. Capacity is not admission:
 * the download/load path still needs a fresh native fit and available-RAM check. */
export function everydayDefaultFor(memoryBytes: number | null | undefined): BundledModel {
  const gb = memoryGb(memoryBytes);
  const choices = gb >= 21 ? [QWEN35_9B, QWEN35_4B] : gb >= 7 ? [QWEN35_4B] : [QWEN3_1_7B, QWEN35_4B];
  return choices.find(m => modelCapability(m)?.everyday && modelCapability(m)?.brickBreaker) ?? QWEN35_4B;
}

/** Shelf entries whose file is at most half of memory. Never empty. */
export function bundledShelfFor(memoryBytes: number | null | undefined): BundledModel[] {
  const gb = memoryGb(memoryBytes);
  if (!gb) return [...BUNDLED_SHELF];
  const fit = BUNDLED_SHELF.filter((x) => x.sizeBytes <= gb * GiB * 0.5);
  return fit.length ? fit : [BUNDLED_SHELF[0]];
}

/** The exact-file target the normal download checks receive. */
export function bundledTarget(x: BundledModel): ChatTarget {
  return { model: x.id, repo: x.repo, file: x.file, sha256: x.sha256, sizeBytes: x.sizeBytes, runtime: "gguf" };
}
