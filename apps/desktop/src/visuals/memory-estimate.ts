import type { Fit, FitClass } from "../lib/fit";
import { fitOf } from "../lib/fit";

const CONTEXT_BASE = 4096;

export type MoeHints = {
  mixtureOfExperts?: boolean;
  /** Shared trunk + active routed experts kept in RAM during a step (not full checkpoint). */
  activeRuntimeBytes?: number;
  /** Full checkpoint size on disk; defaults to the file's sizeBytes. */
  totalWeightBytes?: number;
  /** Measured on this device (e.g. benchmark); omit when unknown. */
  streamSpeedMeasured?: string;
};

export type MachineFitKind = FitClass | "ssdStream";

export type MachineFitResult = Fit & {
  kind: MachineFitKind;
  /** Resident footprint used for the gauge (full weights or active MoE slice). */
  residentBytes: number;
  /** Full on-disk weights when MoE streaming applies. */
  totalWeightBytes?: number;
  /** Measured tok/s text when a benchmark supplied it for this file. */
  streamSpeedMeasured?: string;
};

/** Scale core file fit by context length (heuristic for interactive gauges). */
export function memoryNeedBytes(fileBytes: number, contextTokens: number, machineBytes: number): Fit {
  const scale = Math.max(1, contextTokens / CONTEXT_BASE);
  const needsBytes = Math.ceil((fileBytes * 5 / 3) * scale);
  if (!machineBytes) return { class: "unknown", needsBytes, machineBytes };
  const headroom = machineBytes * 0.6;
  if (needsBytes <= headroom * 0.85) return { class: "fits", needsBytes, machineBytes };
  if (needsBytes <= headroom) return { class: "tight", needsBytes, machineBytes };
  return { class: "tooBig", needsBytes, machineBytes };
}

function classifyFromNeed(needsBytes: number, machineBytes: number): Pick<MachineFitResult, "class" | "kind"> {
  if (!machineBytes) return { class: "unknown", kind: "unknown" };
  const headroom = machineBytes * 0.6;
  if (needsBytes <= headroom * 0.85) return { class: "fits", kind: "fits" };
  if (needsBytes <= headroom) return { class: "tight", kind: "tight" };
  return { class: "tooBig", kind: "tooBig" };
}

export function classifyMachineFit(
  sizeBytes: number,
  contextTokens: number,
  machineBytes: number,
  moe?: MoeHints,
): MachineFitResult {
  const totalWeight = moe?.totalWeightBytes ?? sizeBytes;
  const full = memoryNeedBytes(totalWeight, contextTokens, machineBytes);
  const base: MachineFitResult = {
    ...full,
    kind: full.class,
    residentBytes: full.needsBytes ?? totalWeight,
    totalWeightBytes: moe?.mixtureOfExperts ? totalWeight : undefined,
  };

  if (!moe?.mixtureOfExperts || !moe.activeRuntimeBytes || moe.activeRuntimeBytes <= 0) return base;
  if (full.class !== "tooBig") return base;

  const active = memoryNeedBytes(moe.activeRuntimeBytes, contextTokens, machineBytes);
  const activeKind = classifyFromNeed(active.needsBytes ?? 0, machineBytes);
  if (activeKind.kind === "tooBig" || activeKind.kind === "unknown") return base;

  const measured = moe.streamSpeedMeasured?.trim();
  // Not a plain fit: other readers of `class` must never treat streaming as "fits".
  // The run planner only claims Streams after measuring the SSD; this visual is
  // an unmeasured sketch, so it reads as "tight" and its copy says "may".
  return {
    class: "tight",
    kind: "ssdStream",
    needsBytes: active.needsBytes,
    machineBytes,
    residentBytes: active.needsBytes ?? moe.activeRuntimeBytes,
    totalWeightBytes: totalWeight,
    streamSpeedMeasured: measured || undefined,
  };
}

export function fitForFile(
  row: { sizeBytes?: number | null; fit?: Fit | null; moe?: MoeHints },
  contextTokens: number,
  machineBytes: number,
): MachineFitResult {
  const bytes = row.sizeBytes;
  if (!bytes || bytes <= 0) {
    const fit = fitOf(row, machineBytes);
    return { ...fit, kind: fit.class, residentBytes: fit.needsBytes ?? 0 };
  }
  return classifyMachineFit(bytes, contextTokens, machineBytes, row.moe);
}
