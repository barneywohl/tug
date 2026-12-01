import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./tauri";
import type { Fit } from "./fit";

export type TokBand = {
  low: number;
  high: number;
  source: "estimate" | "measured" | string;
};

export type RunPlan = {
  nGpuLayers: number;
  expertsOnCpu: boolean;
  mmap: boolean;
  mlock: boolean;
  nCtx: number;
  threads: number;
  prefillUbatch: number;
  streamingExperts: boolean;
  expected: TokBand;
};

export type RunPlanUi = {
  fit: Fit;
  runPlan: RunPlan;
  reason: string;
  measuredDecodeTokS: number | null;
};

export function tierHeadline(ui: RunPlanUi): string {
  return ui.reason;
}

export function tokBand(ui: RunPlanUi): string | null {
  if (ui.fit.class === "tooBig") return null;
  const mid = Math.round((ui.runPlan.expected.low + ui.runPlan.expected.high) / 2);
  if (ui.measuredDecodeTokS != null && ui.measuredDecodeTokS > 0) {
    return `Measured on this machine: about ${Math.max(1, Math.round(ui.measuredDecodeTokS * 0.75))} words a second`;
  }
  if (mid > 0) {
    const src = ui.runPlan.expected.source === "measured" ? "Measured" : "Estimated";
    return `${src} · about ${Math.max(1, Math.round(mid * 0.75))} words a second`;
  }
  return null;
}

export function streamsWarning(ui: RunPlanUi): boolean {
  return ui.fit.class === "streams";
}

export async function fetchRunPlan(args: {
  path: string;
  fileSizeBytes: number;
  sha256?: string | null;
}): Promise<RunPlanUi | null> {
  if (!isTauri) return null;
  try {
    return await invoke<RunPlanUi>("desktop_run_plan", {
      path: args.path,
      fileSizeBytes: args.fileSizeBytes,
      sha256: args.sha256 ?? null,
    });
  } catch {
    return null;
  }
}

export async function applyRunPlan(args: {
  modelId: string;
  path: string;
  fileSizeBytes: number;
  sha256?: string | null;
}): Promise<RunPlanUi | null> {
  if (!isTauri) return null;
  try {
    return await invoke<RunPlanUi>("desktop_run_plan_apply", args);
  } catch {
    return null;
  }
}
