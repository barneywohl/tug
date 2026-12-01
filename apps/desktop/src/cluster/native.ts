import { isTauri } from "../lib/tauri";
import { clusterProtoBuildEnabled } from "./clusterProto";
import type { SplitEstimate } from "../../shared-catalog/lib/split-estimate.mjs";
export type Capability = { name: string; chip: string; totalBytes: number; availableBytes: number; budgetBytes: number; backend?: string; computeGops?: number | null; memoryKnown?: boolean; cpuThreads?: number | null; gpuTotalBytes?: number | null; gpuName?: string | null; gpuAvailableBytes?: number | null; unifiedMemory?: boolean };
export type Peer = { id: string; name: string; paired: boolean; online: boolean; capability: Capability | null; linkMbps: number | null; linkLabel?: string | null };
export type ClusterParticipant = { id: string; name: string; local: boolean; layers: number; backend: string; budgetBytes: number };
export type ClusterPeerSetup = {
  id: string; peerName: string; phase: ClusterSetup["phase"]; source: "local" | "download" | "host";
  bytesDone: number; totalBytes: number; estimatedSeconds?: number | null; linkMbps?: number | null;
};
export type ClusterSetup = {
  modelId: string; model: string; peerName: string;
  phase: "measuring" | "ready" | "checking" | "downloading" | "streaming" | "loading" | "running";
  bytesDone: number; totalBytes: number;
  source: "local" | "download" | "host";
  /** Estimate for the stated transfer source, never an internet estimate from LAN speed. */
  estimatedSeconds?: number | null;
  linkMbps?: number | null;
  participants?: ClusterPeerSetup[];
};
export type ClusterPerf = { estimatedGenTokS?: number | null; measuredGenTokS?: number | null };
export type ClusterView = {
  enabled: boolean; local: Capability; peers: Peer[];
  pairing: { name: string; code: string; approved: boolean; secondsLeft: number } | null;
  sharingWith: string | null;
  topology: { model: string; layers: number; localLayers: number; peerLayers: number; peerName: string; peerId: string; state: string; participants?: ClusterParticipant[]; estimate?: SplitEstimate | null } | null;
  notice: string | null;
  setup?: ClusterSetup | null;
  perf?: ClusterPerf;
};
export type ClusterClient = {
  view(): Promise<ClusterView>; enable(enabled: boolean): Promise<ClusterView>;
  pair(id: string): Promise<ClusterView>; confirm(): Promise<ClusterView>;
  cancel(): Promise<ClusterView>;   forget(id: string): Promise<ClusterView>;
  connectManual(address: string): Promise<ClusterView>;
  prepareModel(modelId: string, download?: boolean, excludePeerIds?: string[]): Promise<ClusterView>;
  subscribe(cb: (view: ClusterView) => void): Promise<() => void>;
  /** One-tap Stop for a split model (Tug split). Optional so older fixtures still type-check. */
  stopSplit?(): Promise<ClusterView>;
};
async function command(name: string, args?: Record<string, unknown>): Promise<ClusterView> {
  if (!clusterProtoBuildEnabled() || !isTauri) throw new Error("Open the desktop review app to share memory.");
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<ClusterView>(name, args);
}
export const clusterApi: ClusterClient = {
  view: () => command("cluster_view"), enable: enabled => command("cluster_enable", { enabled }),
  pair: id => command("cluster_pair", { id }), confirm: () => command("cluster_confirm"),
  cancel: () => command("cluster_cancel"), forget: id => command("cluster_forget", { id }),
  connectManual: address => command("cluster_connect_manual", { address }),
  stopSplit: () => command("cluster_stop_split"),
  prepareModel: (modelId, download = false, excludePeerIds) =>
    command("cluster_prepare_model", { modelId, download, excludePeerIds }),
  subscribe: async cb => {
    if (!isTauri || !clusterProtoBuildEnabled()) return () => {};
    const { listen } = await import("@tauri-apps/api/event");
    return listen<ClusterView>("cluster://view", event => cb(event.payload));
  },
};
