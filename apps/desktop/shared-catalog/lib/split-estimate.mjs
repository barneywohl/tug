// Honest slow-lane speed for a model split across a person's own computers.
// Mirrors apps/desktop/src-tauri/src/cluster/estimate.rs exactly; the parity
// fixture (split-estimate-fixture.json) is checked by both test suites.
// One token reads every weight once (memory bound on each computer) and crosses
// the network once per helper. An estimate band, never faster than one computer.

/** Effective decode memory speed in GB/s, [low, high]. */
export function effectiveGbps(backend, chip = '', unified = false) {
  const c = String(chip || '').toLowerCase();
  if (backend === 'metal') {
    if (c.includes('ultra')) return [300, 550];
    if (c.includes('max')) return [200, 350];
    if (c.includes('pro')) return [100, 180];
    return [50, 90];
  }
  if (backend === 'cuda') return [200, 700];
  if (backend === 'vulkan') return unified ? [30, 80] : [100, 400];
  return [8, 30];
}

const HOP_BYTES = [64 * 1024, 512 * 1024];
const HOP_ROUND_TRIPS = [2, 6];
const round1 = v => Math.round(v * 10) / 10;

/**
 * @param {{bytes:number, backend:string, chip?:string, unifiedMemory?:boolean}[]} parts
 * @param {number|null|undefined} linkMbps slowest measured link to any helper
 * @param {number|null|undefined} rttMs measured round trip, if known
 * @returns {{lowTokS:number, highTokS:number, limit:'memory'|'network', slowLane:true}|null}
 */
export function estimateSplit(parts, linkMbps, rttMs) {
  if (!Array.isArray(parts) || parts.length < 2 || parts.some(p => !(p.bytes > 0))) return null;
  if (!(Number.isFinite(linkMbps) && linkMbps > 0)) return null;
  const linkBps = linkMbps * 1e6;
  let rttLow, rttHigh;
  if (Number.isFinite(rttMs) && rttMs > 0) { rttLow = rttHigh = rttMs / 1000; }
  else if (linkMbps < 300) { rttLow = 0.002; rttHigh = 0.008; }
  else { rttLow = 0.0003; rttHigh = 0.002; }
  let fast = 0, slow = 0;
  for (const p of parts) {
    const [lo, hi] = effectiveGbps(p.backend, p.chip, !!p.unifiedMemory);
    fast += p.bytes / (hi * 1e9);
    slow += p.bytes / (lo * 1e9);
  }
  const helpers = parts.length - 1;
  const hopFast = helpers * (HOP_ROUND_TRIPS[0] * rttLow + HOP_BYTES[0] * 8 / linkBps);
  const hopSlow = helpers * (HOP_ROUND_TRIPS[1] * rttHigh + HOP_BYTES[1] * 8 / linkBps);
  const tFast = fast + hopFast, tSlow = slow + hopSlow;
  if (!(tFast > 0 && tSlow > 0)) return null;
  let low = round1(1 / tSlow);
  const high = round1(1 / tFast);
  if (low <= 0) low = 0.1;
  return { lowTokS: low, highTokS: Math.max(high, low), limit: hopSlow > slow ? 'network' : 'memory', slowLane: true };
}

/** Spread model bytes over computers by planned layers (integer math, like Rust). */
export function partsForPlan(modelBytes, layers, machines) {
  const total = layers.reduce((a, n) => a + n, 0);
  if (!total || layers.length !== machines.length) return [];
  return layers.map((n, i) => ({ bytes: Number((BigInt(modelBytes) * BigInt(n)) / BigInt(total)), backend: machines[i].backend, chip: machines[i].chip || '', unifiedMemory: !!machines[i].unifiedMemory }));
}

/** Slow lane words. No dashes (UI copy rule). */
export function speedWords(e) {
  const fmt = v => (v >= 10 ? String(Math.round(v)) : String(v));
  return Math.abs(e.highTokS - e.lowTokS) < 0.05
    ? `About ${fmt(e.lowTokS)} tokens a second (estimate)`
    : `About ${fmt(e.lowTokS)} to ${fmt(e.highTokS)} tokens a second (estimate)`;
}

export const AUTO_SPLIT_FLOOR_TOK_S = 0.5;
