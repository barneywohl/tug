import { tugIslandEnabled } from "../activity-island/flag";
/**
 * Tug split (founder: "models should be able to be split like exo"): the honest slow-lane
 * speed line and the one-tap Stop. The estimate is the shared band in
 * shared-catalog/lib/split-estimate.mjs (Rust twin: cluster/estimate.rs, parity fixture).
 * Build flag VITE_HB_TUG_SPLIT=1 enables this speed display, slow-lane label and Stop.
 * Flags-off Computer sharing retains the 0.2.98 display.
 */
import { estimateSplit, partsForPlan, speedWords } from "../../shared-catalog/lib/split-estimate.mjs";
import type { ClusterView } from "./native";

export function tugSplitOn(): boolean {
  return import.meta.env.VITE_HB_TUG_SPLIT === "1";
}

export const SLOW_LANE_LINE = "Slow lane: this model is split across your computers, so answers come slower than on one computer.";

/** Measured beats estimated; no measured link means no number at all. */
export function speedLine(view: ClusterView | null | undefined): string {
  const measured = view?.perf?.measuredGenTokS;
  if (measured != null && measured > 0) {
    const m = Math.round(measured * 10) / 10;
    return `About ${m >= 10 ? Math.round(m) : m} measured on the last shared run`;
  }
  const t = view?.topology;
  if (t?.estimate) return speedWords(t.estimate);
  const participants = t?.participants ?? [];
  const bytes = view?.setup?.totalBytes;
  // Every helper needs its own measured link: one fast link never vouches for another.
  const helperLinks = participants.filter(p => !p.local).map(p => view?.peers.find(peer => peer.id === p.id)?.linkMbps);
  const allMeasured = helperLinks.length > 0 && helperLinks.every(n => n != null && Number.isFinite(n) && n > 0);
  if (participants.length >= 2 && bytes && bytes > 0 && allMeasured) {
    const machines = participants.map(p => {
      const cap = p.local ? view?.local : view?.peers.find(peer => peer.id === p.id)?.capability;
      return { backend: p.backend, chip: cap?.chip ?? "", unifiedMemory: !!cap?.unifiedMemory };
    });
    const e = estimateSplit(partsForPlan(bytes, participants.map(p => p.layers), machines), Math.min(...(helperLinks as number[])), null);
    if (e) return speedWords(e);
  }
  return "Not measured yet";
}

/** The labeled slow lane with its one-tap Stop, shown while a split model runs on this computer. */
export function SlowLane({ view, busy, onStop }: { view: ClusterView | null | undefined; busy?: boolean; onStop?: () => void }) {
  const t = view?.topology;
  if (tugIslandEnabled() || !view || view.sharingWith || t?.state !== "running") return null;
  return <div className="cluster-slow-lane" role="status">
    <p>{SLOW_LANE_LINE}</p>
    <p className="cluster-muted">{speedLine(view)}</p>
    {onStop && <button className="qbtn" disabled={busy} onClick={onStop}>Stop</button>}
  </div>;
}
