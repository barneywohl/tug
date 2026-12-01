import type { ClusterView } from "./native";

/** Match native split admission's 20% planning allowance, without starting allocation. */
export function needsClusterSetup(view: ClusterView | null, model: { id?: string; sizeBytes: number | null } | null): boolean {
  return !!view?.enabled && view.sharingWith === null &&
    view.peers.some(peer => peer.paired && peer.online) &&
    ((model?.id != null && view.setup?.modelId === model.id && view.setup.phase === "ready") ||
      (model?.sizeBytes != null && Number.isFinite(model.sizeBytes) && model.sizeBytes > 0 &&
        model.sizeBytes * 1.2 > view.local.budgetBytes));
}
