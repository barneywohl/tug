import { useSyncExternalStore } from "react";
import { api } from "./api";
import { createEngineStatusStore } from "./engine-status-store";

const liveStatus = createEngineStatusStore(api);
/** One live native display snapshot shared by Sidebar and Discover. */
export function useEngineStatus() {
  return useSyncExternalStore(liveStatus.subscribe, liveStatus.getSnapshot, () => null);
}
