/**
 * Bridge to the Rust core, with an honest browser fallback.
 *
 * In the packaged app these call the REAL Rust commands (`probe_machine`,
 * `launch_context`) and the callback-driven `probe://step` events. When the page
 * is loaded in a plain browser (dev preview / screenshots, no Tauri runtime),
 * the fallback still drives every step from a REAL capability read — never a
 * timer — so the "no faked progress" law (handoff §6.1/§7.1) holds in both modes.
 * The fallback's numbers come from `navigator.deviceMemory` etc. and are marked
 * approximate; they are never invented.
 */

export type MachineProbe = {
  memoryGb: number;
  memoryBytes: number;
  /** Unavailable in a browser or an older native core; never infer it from capacity. */
  availableMemoryBytes?: number;
  /** Reported by the native build, never assumed by the renderer. */
  gemma4Supported?: boolean;
  chip: string;
  gpuLibsPresent: boolean;
  arch: string;
  osFamily: string;
  machineLabel: string;
  weak: boolean;
  accelerator: string;
  /** Graphics adapter name from the native probe (older cores omit it). Display only. */
  gpuName?: string | null;
  /** Integrated graphics that uses system memory (Apple silicon, Intel without dedicated VRAM). */
  gpuSharedMemory?: boolean;
};

export type LaunchContext = {
  osFamily: string;
  arch: string;
  machineLabel: string;
  downloadedProgramCount: number;
  isReinstall: boolean;
  /** First run finished before and nothing is downloaded: open the app, not Welcome. */
  returning?: boolean;
  /** The device check finished (or the app was entered) on this profile once. */
  firstRunDone?: boolean;
  firstChatEnabled?: boolean;
  firstChatCompleted?: boolean;
  /** Review-only (HB_START_ROUTE): open on this hash route instead of the launch router. */
  startRoute?: string | null;
};

export type ProbeStepName = "memory" | "chip" | "fit";

export const isTauri: boolean =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

function machineLabelFor(osFamily: string): string {
  if (osFamily === "macos") return "this Mac";
  if (osFamily === "windows") return "this PC";
  return "this device";
}

function browserOsFamily(): string {
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("mac")) return "macos";
  if (ua.includes("win")) return "windows";
  if (ua.includes("cros")) return "chromeos";
  if (ua.includes("linux") || ua.includes("android")) return "linux";
  return "other";
}

export async function getLaunchContext(): Promise<LaunchContext> {
  if (isTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<LaunchContext>("launch_context");
  }
  const osFamily = browserOsFamily();
  return {
    osFamily,
    arch: "browser",
    machineLabel: machineLabelFor(osFamily),
    downloadedProgramCount: 0,
    isReinstall: false,
    returning: false,
    startRoute: null,
  };
}

/**
 * Persist that first run is done (device checked or app entered), so later
 * launches skip Welcome. Best effort: a failed write only means Welcome again.
 */
export async function markFirstRunDone(): Promise<void> {
  if (!isTauri) return;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("first_run_mark_done");
  } catch { /* Welcome again next launch; nothing else depends on it. */ }
}

/**
 * Run the machine probe. `onStep` fires once per real probe as it completes.
 * Returns the measured profile.
 */
export async function runProbe(
  onStep: (step: ProbeStepName) => void,
): Promise<MachineProbe> {
  if (isTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    const { listen } = await import("@tauri-apps/api/event");
    const unlisten = await listen<{ step: ProbeStepName; done: boolean }>(
      "probe://step",
      (e) => {
        if (e.payload?.done) onStep(e.payload.step);
      },
    );
    try {
      return await invoke<MachineProbe>("probe_machine");
    } finally {
      unlisten();
    }
  }

  // --- Browser fallback: real capability reads, emitted as each completes ---
  const osFamily = browserOsFamily();

  // probe 1: memory (navigator.deviceMemory is in GiB; capped at 8 in Chrome).
  const dm = (navigator as unknown as { deviceMemory?: number }).deviceMemory;
  const memoryGb = typeof dm === "number" && dm > 0 ? dm : 0;
  const memoryBytes = memoryGb * 1024 * 1024 * 1024;
  onStep("memory");

  // probe 2: chip (platform + logical cores — a real read).
  const cores = navigator.hardwareConcurrency || 0;
  const plat =
    (navigator as unknown as { userAgentData?: { platform?: string } })
      .userAgentData?.platform || navigator.platform || osFamily;
  const chip = cores ? `${plat} (${cores} cores)` : String(plat);
  onStep("chip");

  // probe 3: fit (real GPU-capability read: WebGL2 / WebGPU).
  const gpuLibsPresent = detectBrowserGpu();
  const accelerator = gpuLibsPresent && osFamily === "macos" ? "metal" : gpuLibsPresent ? "vulkan" : "cpu";
  const weak = memoryGb > 0 && memoryGb <= 8;
  onStep("fit");

  return {
    memoryGb,
    memoryBytes,
    chip,
    gpuLibsPresent,
    arch: "browser",
    osFamily,
    machineLabel: machineLabelFor(osFamily),
    weak,
    accelerator,
  };
}

function detectBrowserGpu(): boolean {
  try {
    if ("gpu" in navigator) return true; // WebGPU
    const c = document.createElement("canvas");
    return !!(c.getContext("webgl2") || c.getContext("webgl"));
  } catch {
    return false;
  }
}

/** Open the web library (the honest exit for Linux/Chromebook/aged-out doors). */
export async function openWebLibrary(): Promise<void> {
  const url = "https://huggingbay.xyz/";
  if (isTauri) {
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
    return;
  }
  window.open(url, "_blank", "noopener");
}
