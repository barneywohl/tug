import { isTauri } from "../lib/tauri";
import { W3 } from "../lib/locks-w3w4";

/** True when the loaded model runs on the CPU because it measured faster than the GPU here. */
export async function cpuFasterThanGpu(): Promise<boolean> {
  if (!isTauri) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const note = await invoke<{ cpuFasterThanGpu?: boolean }>("engine_backend_note");
    return note?.cpuFasterThanGpu === true;
  } catch {
    return false;
  }
}

/** The device line under the first reply caption (machine slot applied by the caller). */
export function deviceLine(device: string | null | undefined, cpuFaster: boolean): string {
  if (device === "gpu") return W3.L20_GPU;
  return cpuFaster ? W3.L20_CPU_FASTER : W3.L20_CPU;
}
