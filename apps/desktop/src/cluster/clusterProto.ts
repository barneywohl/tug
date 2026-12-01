/**
 * Desktop cluster proto facade (llama.cpp RPC split). Build flag: __CLUSTER_PROTO__.
 * Control plane logic lives in cluster-proto/lib (Node-tested); UI calls this thin layer.
 */

export type ClusterNode = {
  peerId: string;
  label: string;
  freeMemoryBytes: number;
  linkMbps: number;
};

export type SplitPlan =
  | { ok: true; splits: Array<{ peerId: string; layers: number }>; tensorSplitArg: string }
  | { ok: false; reason: string };

export type PerfEstimate =
  | {
      ok: true;
      expectedGenTokS: number;
      rangeGenTokS: [number, number];
      assumptions: string[];
      limitingFactor: string;
    }
  | { ok: false; reason: string };

export function clusterProtoBuildEnabled(): boolean {
  return typeof __CLUSTER_PROTO__ !== "undefined" && __CLUSTER_PROTO__ === true;
}

/** In-browser planner mirrors cluster-proto/lib/split-planner.mjs (kept in sync for UI preview). */
export function planLayerSplit(totalLayers: number, nodes: ClusterNode[]): SplitPlan {
  if (!Number.isInteger(totalLayers) || totalLayers < 1) return { ok: false, reason: "invalid-total-layers" };
  if (nodes.length < 1) return { ok: false, reason: "no-nodes" };
  const cleaned = nodes.map(n => ({
    peerId: n.peerId,
    mem: n.freeMemoryBytes,
    mbps: n.linkMbps,
  }));
  if (cleaned.some(n => !n.peerId || n.mem <= 0 || n.mbps <= 0)) return { ok: false, reason: "invalid-node" };
  const memSum = cleaned.reduce((a, n) => a + n.mem, 0);
  const maxMbps = Math.max(...cleaned.map(n => n.mbps));
  const floats = cleaned.map(n => (n.mem / memSum) * Math.min(1, n.mbps / maxMbps) * totalLayers);
  const floors = floats.map(f => Math.floor(f));
  let assigned = floors.reduce((a, b) => a + b, 0);
  const layers = [...floors];
  const order = floats.map((f, i) => ({ i, r: f - floors[i] })).sort((a, b) => b.r - a.r);
  let k = 0;
  while (assigned < totalLayers) {
    layers[order[k % order.length].i] += 1;
    assigned += 1;
    k += 1;
  }
  if (layers.some(l => l < 1)) return { ok: false, reason: "too-many-nodes-for-layers" };
  const splits = cleaned.map((n, i) => ({ peerId: n.peerId, layers: layers[i] }));
  return { ok: true, splits, tensorSplitArg: splits.map(s => String(s.layers)).join(",") };
}

export function estimatePerf(linkMbps: number, modelSizeGiB: number, nodeCount: number): PerfEstimate {
  if (linkMbps <= 0) return { ok: false, reason: "invalid-link" };
  if (modelSizeGiB <= 0) return { ok: false, reason: "invalid-model-size" };
  if (nodeCount < 2) return { ok: false, reason: "need-two-nodes" };
  const baseline = 64;
  const rpcPenalty = 0.92;
  const linkGiBps = (linkMbps * 1_000_000) / 8 / 1024 ** 3;
  const activationsPerTokenGiB = (modelSizeGiB / nodeCount) * 0.02;
  const linkBoundTokS = linkGiBps / Math.max(activationsPerTokenGiB, 1e-6);
  const computeTokS = baseline * rpcPenalty;
  const expected = Math.min(computeTokS, linkBoundTokS);
  return {
    ok: true,
    expectedGenTokS: Math.round(expected * 10) / 10,
    rangeGenTokS: [Math.round(expected * 0.85 * 10) / 10, Math.round(Math.min(baseline, expected * 1.08) * 10) / 10],
    assumptions: [
      "CPU-only spike harness; your hardware may differ.",
      "LAN only; public IPs are refused.",
      "Estimate is before you start; measured speed may differ.",
    ],
    limitingFactor: linkBoundTokS < computeTokS ? "link" : "compute",
  };
}
