import { modelCapability } from "../home/model-capability";
import { memoryGb, PHI4_MINI, GEMMA4_E4B, QWEN3_0_6B, QWEN3_1_7B, QWEN35_4B, QWEN35_9B, SIXTEEN_GB_CLASS_MIN, type BundledModel } from "../home/bundled-models";

export type FirstModelPlatform = { osFamily?: string; arch?: string; accelerator?: string; gpuName?: string | null; gemma4Supported?: boolean; loadedModelId?: string };
export const GiB = 1024 ** 3;
/** First download selection is opt-in with VITE_HB_TUG_ONE_FIRST_DOWNLOAD. */
export const oneFirstDownload = (): boolean => import.meta.env.VITE_HB_TUG_ONE_FIRST_DOWNLOAD === "1";
export const SMALL_MODEL_AVAILABLE_BYTES = 5.5 * GiB;
export const isAppleSilicon = (p: FirstModelPlatform) => p.osFamily === "macos" && /^(aarch64|arm64)$/.test(p.arch ?? "");
export const isX86 = (p: FirstModelPlatform) => /^(x86_64|amd64|x64|x86|i686)$/.test(p.arch ?? "");
export function availableBytes(total: number, free?: number): number {
  return typeof free === "number" && Number.isFinite(free) && free > 0 && free <= total ? free : 0;
}
/** FIRST_MODEL_DEFAULTS_CAPABILITY_CX1. Binary GiB, never inferred from capacity.
 * null means offer a choice without downloading or loading a model. */
export function firstRunModelFor(memoryBytes: number, availableMemoryBytes?: number, platform: FirstModelPlatform = {}): BundledModel | null {
  const gb = memoryGb(memoryBytes), free = availableBytes(memoryBytes, availableMemoryBytes);
  const qualified = (model: BundledModel) => {
    const receipt = modelCapability(model);
    return receipt?.everyday && receipt.brickBreaker && gb >= (receipt.minDefaultMemoryGiB ?? 0) && free >= receipt.minAvailableGiB * GiB;
  };
  if (gb >= SIXTEEN_GB_CLASS_MIN) {
    // Keep the existing recommendation on Apple silicon.
    if (isAppleSilicon(platform)) {
      if (gb >= 21 && qualified(QWEN35_9B)) return QWEN35_9B;
      if (platform.gemma4Supported === true && qualified(GEMMA4_E4B)) return GEMMA4_E4B;
      return qualified(QWEN35_4B) ? QWEN35_4B : null;
    }
    if (isX86(platform) && /^(windows|linux)$/.test(platform.osFamily ?? "") && /^(cpu|cuda|vulkan)$/.test(platform.accelerator ?? "")) {
      // Offer the smaller file for first chat on the measured UHD 630 path.
      // It covers starter play and short questions within its own RAM gate.
      if (platform.osFamily === "windows" && gb < 21 && platform.accelerator !== "cuda"
          && /^intel\(r\) uhd graphics 630$/i.test(platform.gpuName?.trim() ?? "")) {
        const small = modelCapability(QWEN3_1_7B);
        return small?.brickBreaker && free >= small.minAvailableGiB * GiB ? QWEN3_1_7B : null;
      }
      // A small GPU gets no speculative extra RAM credit. These are CPU-resident
      // admission gates; the native loader still checks its exact GPU run plan.
      const picks = [QWEN35_9B, ...(platform.gemma4Supported === true ? [GEMMA4_E4B] : []), QWEN35_4B, PHI4_MINI, QWEN3_1_7B];
      // A 16 GB laptop gets a model suitable for answers and code generation,
      // so the first build does not ask for a second download. Larger machines keep the stronger chat default.
      if (oneFirstDownload() && gb < 21) {
        const builds = picks.filter(model => qualified(model) && modelCapability(model)?.rawGame);
        if (builds.length) return builds.sort((a, b) => (modelCapability(b)?.priority ?? 0) - (modelCapability(a)?.priority ?? 0))[0];
      }
      return picks.filter(qualified).sort((a, b) => (modelCapability(b)?.priority ?? 0) - (modelCapability(a)?.priority ?? 0))[0] ?? null;
    }
    return null;
  }
  const picks = gb >= 7 ? [QWEN35_4B, PHI4_MINI, QWEN3_1_7B] : [QWEN3_1_7B];
  return picks.filter(qualified).sort((a, b) => (modelCapability(b)?.priority ?? 0) - (modelCapability(a)?.priority ?? 0))[0] ?? null;
}
/** D-reco-gpu-updates (0.2.115): the one recommended download for this computer, shared by the
 * first "hi", Home's "Recommended model" card and Just Ask. Same rules and flag as firstRunModelFor,
 * but judged on total memory and capability, so the name on screen does not flip as apps open
 * and close. Live free RAM stays a separate admission check before any load. */
export function recommendedModelFor(memoryBytes: number, platform: FirstModelPlatform = {}): BundledModel | null {
  return memoryBytes > 0 && Number.isFinite(memoryBytes) ? firstRunModelFor(memoryBytes, memoryBytes, platform) : null;
}
/** Include old exact downloads so a relaunch preserves the person's choice. */
export function firstRunModelsFor(memoryBytes: number) {
  const gb = memoryGb(memoryBytes);
  return [ ...(gb >= SIXTEEN_GB_CLASS_MIN ? [GEMMA4_E4B, QWEN35_9B] : []), ...(gb >= 7 ? [QWEN35_4B, PHI4_MINI] : []), QWEN3_1_7B, QWEN3_0_6B ];
}
