import { invoke } from "@tauri-apps/api/core";
import { projectDesktopRecommendation } from "../../shared-catalog/lib/desktop-machine-recommendation.mjs";
import { isTauri } from "./tauri";

export type HardwareRecommendationView = ReturnType<typeof projectDesktopRecommendation> & {
  hardwareQuery: string | null;
};

export type HardwareRecommendationPayload = {
  facts: {
    memoryGb: number;
    memoryBytes: number;
    chip: string;
    gpuLibsPresent: boolean;
    arch: string;
    osFamily: string;
    machineLabel: string;
    accelerator: string;
  };
  hardwareQuery: string;
  url: string;
  document: Record<string, unknown>;
};

export function viewFromPayload(payload: HardwareRecommendationPayload): HardwareRecommendationView {
  const machineLabel = payload.facts.machineLabel || "this device";
  const projected = projectDesktopRecommendation(payload.document, machineLabel);
  return { ...projected, hardwareQuery: payload.hardwareQuery };
}

export async function fetchHardwareChatRecommendation(): Promise<HardwareRecommendationView> {
  if (!isTauri) throw new Error("Open the desktop app to check a hardware recommendation.");
  const payload = await invoke<HardwareRecommendationPayload>("hardware_chat_recommendation");
  return viewFromPayload(payload);
}
