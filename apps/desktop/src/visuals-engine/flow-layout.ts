/**
 * Layered layout for small flows (up to 30 steps): break cycles, longest-path
 * layers, barycenter ordering, then even spacing. Pure and deterministic, so the
 * same spec always draws the same picture.
 */
import type { FlowEdge, FlowNode } from './spec';

export type Placed = { id: string; layer: number; order: number; x: number; y: number; w: number; h: number };
export type Routed = { from: string; to: string; label?: string; back: boolean; d: string; mx: number; my: number };
export type FlowLayout = { nodes: Placed[]; edges: Routed[]; width: number; height: number; direction: 'LR' | 'TB' };

export function layoutFlow(nodes: FlowNode[], edges: FlowEdge[], opts: { width: number; direction: 'LR' | 'TB'; nodeW: number; nodeH: (n: FlowNode) => number }): FlowLayout {
  const ids = nodes.map(n => n.id);
  const index = new Map(ids.map((id, i) => [id, i]));
  const out = new Map<string, string[]>(ids.map(id => [id, []]));
  // 1. Back edges (found by DFS in the given order) do not count for layering.
  const back = new Set<number>();
  const state = new Map<string, 0 | 1 | 2>();
  const adj = new Map<string, { to: string; k: number }[]>(ids.map(id => [id, []]));
  edges.forEach((e, k) => adj.get(e.from)?.push({ to: e.to, k }));
  const dfs = (id: string) => {
    state.set(id, 1);
    for (const { to, k } of adj.get(id) ?? []) {
      const s = state.get(to) ?? 0;
      if (s === 1) back.add(k); else if (s === 0) dfs(to);
    }
    state.set(id, 2);
  };
  for (const id of ids) if (!state.get(id)) dfs(id);
  edges.forEach((e, k) => { if (!back.has(k)) out.get(e.from)?.push(e.to); });
  // 2. Longest path from the sources.
  const layer = new Map<string, number>(ids.map(id => [id, 0]));
  const indeg = new Map<string, number>(ids.map(id => [id, 0]));
  for (const [, tos] of out) for (const t of tos) indeg.set(t, (indeg.get(t) ?? 0) + 1);
  const queue = ids.filter(id => !indeg.get(id));
  while (queue.length) {
    const id = queue.shift()!;
    for (const t of out.get(id) ?? []) {
      layer.set(t, Math.max(layer.get(t)!, layer.get(id)! + 1));
      indeg.set(t, indeg.get(t)! - 1);
      if (!indeg.get(t)) queue.push(t);
    }
  }
  const layers: string[][] = [];
  for (const id of ids) (layers[layer.get(id)!] ??= []).push(id);
  // 3. Barycenter sweeps to reduce crossings.
  const pos = () => new Map(layers.flatMap(l => l.map((id, i) => [id, i] as const)));
  const preds = new Map<string, string[]>(ids.map(id => [id, []]));
  for (const [f, tos] of out) for (const t of tos) preds.get(t)!.push(f);
  for (let sweep = 0; sweep < 4; sweep++) {
    const p = pos();
    const down = sweep % 2 === 0;
    for (let li = down ? 1 : layers.length - 2; down ? li < layers.length : li >= 0; li += down ? 1 : -1) {
      const bary = (id: string) => {
        const ns = down ? preds.get(id)! : out.get(id)!;
        return ns.length ? ns.reduce((a, n) => a + p.get(n)!, 0) / ns.length : p.get(id)!;
      };
      layers[li] = [...layers[li]].sort((a, b) => bary(a) - bary(b) || index.get(a)! - index.get(b)!);
    }
  }
  // 4. Place. Too many layers for the width: go top to bottom.
  const maxPer = Math.max(...layers.map(l => l.length));
  const gapMain = 56, gapCross = 18;
  let direction = opts.direction;
  if (direction === 'LR' && layers.length * (opts.nodeW + gapMain) - gapMain > opts.width - 24) direction = 'TB';
  const nodeW = direction === 'TB' ? Math.max(96, Math.min(opts.nodeW + 40, (opts.width - 24 - (maxPer - 1) * gapCross) / maxPer)) : opts.nodeW;
  const byId = new Map(nodes.map(n => [n.id, n]));
  const heights = new Map(ids.map(id => [id, opts.nodeH(byId.get(id)!)]));
  const rowH = Math.max(...heights.values());
  const placed: Placed[] = [];
  let width: number, height: number;
  if (direction === 'LR') {
    const total = layers.length * nodeW + (layers.length - 1) * gapMain;
    const ox = Math.max(12, (opts.width - total) / 2);
    height = maxPer * rowH + (maxPer - 1) * gapCross + 24;
    layers.forEach((l, li) => {
      const span = l.length * rowH + (l.length - 1) * gapCross;
      l.forEach((id, oi) => placed.push({ id, layer: li, order: oi, x: ox + li * (nodeW + gapMain), y: 12 + (height - 24 - span) / 2 + oi * (rowH + gapCross) + (rowH - heights.get(id)!) / 2, w: nodeW, h: heights.get(id)! }));
    });
    width = opts.width;
  } else {
    width = Math.max(opts.width, maxPer * nodeW + (maxPer - 1) * gapCross + 24);
    height = layers.length * rowH + (layers.length - 1) * (gapMain - 16) + 24;
    layers.forEach((l, li) => {
      const span = l.length * nodeW + (l.length - 1) * gapCross;
      l.forEach((id, oi) => placed.push({ id, layer: li, order: oi, x: (width - span) / 2 + oi * (nodeW + gapCross), y: 12 + li * (rowH + gapMain - 16), w: nodeW, h: heights.get(id)! }));
    });
  }
  const at = new Map(placed.map(p => [p.id, p]));
  const minX = Math.min(...placed.map(p => p.x)), maxX = Math.max(...placed.map(p => p.x + p.w));
  const f = (n: number) => Math.round(n * 10) / 10;
  const routed: Routed[] = edges.map((e, k) => {
    const a = at.get(e.from)!, b = at.get(e.to)!;
    const isBack = back.has(k) || (direction === 'LR' ? b.layer <= a.layer : b.layer <= a.layer);
    let d: string, mx: number, my: number;
    if (direction === 'LR') {
      if (!isBack) {
        const x1 = a.x + a.w, y1 = a.y + a.h / 2, x2 = b.x - 6, y2 = b.y + b.h / 2, c = (x2 - x1) / 2;
        d = `M${f(x1)} ${f(y1)}C${f(x1 + c)} ${f(y1)} ${f(x2 - c)} ${f(y2)} ${f(x2)} ${f(y2)}`; mx = (x1 + x2) / 2; my = (y1 + y2) / 2;
      } else { // loop back under the nodes
        const x1 = a.x + a.w / 2, y1 = a.y + a.h, x2 = b.x + b.w / 2, y2 = b.y + b.h + 6, low = Math.max(a.y + a.h, b.y + b.h) + 22;
        d = `M${f(x1)} ${f(y1)}C${f(x1)} ${f(low)} ${f(x2)} ${f(low)} ${f(x2)} ${f(y2)}`; mx = (x1 + x2) / 2; my = low - 4;
      }
    } else if (!isBack) {
      const x1 = a.x + a.w / 2, y1 = a.y + a.h, x2 = b.x + b.w / 2, y2 = b.y - 6, c = (y2 - y1) / 2;
      d = `M${f(x1)} ${f(y1)}C${f(x1)} ${f(y1 + c)} ${f(x2)} ${f(y2 - c)} ${f(x2)} ${f(y2)}`; mx = (x1 + x2) / 2; my = (y1 + y2) / 2;
    } else {
      // Loop back around the outside, on the source's side (left only when there is room), so it never
      // crosses a step. Control points sit 4/3 past the lane so the curve's real extreme reaches it.
      const left = a.x + a.w / 2 < (minX + maxX) / 2 && minX - 26 >= 8;
      const x1 = left ? a.x : a.x + a.w, y1 = a.y + a.h / 2;
      const x2 = left ? b.x - 6 : b.x + b.w + 6, y2 = b.y + b.h / 2;
      const lane = left ? minX - 22 : maxX + 22;
      const c = (x: number) => x + (lane - x) * 4 / 3;
      d = `M${f(x1)} ${f(y1)}C${f(c(x1))} ${f(y1)} ${f(c(x2))} ${f(y2)} ${f(x2)} ${f(y2)}`; mx = lane; my = (y1 + y2) / 2;
      if (!left) width = Math.max(width, lane + 60);
    }
    return { from: e.from, to: e.to, ...(e.label ? { label: e.label } : {}), back: isBack, d, mx, my };
  });
  if (direction === 'LR') height += routed.some(r => r.back) ? 26 : 0;
  return { nodes: placed, edges: routed, width, height, direction };
}
