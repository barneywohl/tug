/** Numbers, ticks and dates for Tug visuals. Tabular figures come from CSS / SVG attributes. */

const CURRENCY = /^[$€£¥₹]$/;

const trimZero = (s: string) => s.replace(/\.0+$/, '').replace(/(\.\d*?)0+$/, '$1');

/**
 * compact (axis ticks, direct labels): 1234567 -> "1.2M", 0.00012 -> "0.00012".
 * full (hover card, View data, descriptions): the number as written, up to 6 significant
 * digits, never rounded to a different value at normal sizes (1234.56 stays 1,234.56).
 * A nonzero value never prints as 0. Currency before, % stuck on, other units after a space.
 */
export function formatValue(value: number | null | undefined, unit?: string, compact = false): string {
  if (value == null || !Number.isFinite(value)) return 'No data';
  const abs = Math.abs(value);
  let body: string;
  if (compact && abs >= 1e12) body = `${trimZero((value / 1e12).toFixed(1))}T`;
  else if (compact && abs >= 1e9) body = `${trimZero((value / 1e9).toFixed(1))}B`;
  else if (compact && abs >= 1e6) body = `${trimZero((value / 1e6).toFixed(1))}M`;
  else if (compact && abs >= 1e4) body = `${trimZero((value / 1e3).toFixed(abs >= 1e5 ? 0 : 1))}K`;
  else if (abs === 0) body = '0';
  else if (abs < 1) body = value.toLocaleString('en-US', { maximumSignificantDigits: compact ? 3 : 6 });
  else if (compact) body = value.toLocaleString('en-US', { maximumFractionDigits: abs < 10 ? 2 : abs < 1000 ? 1 : 0 });
  else body = value.toLocaleString('en-US', { maximumFractionDigits: abs >= 1e6 ? 0 : 4 });
  if (!unit) return body;
  if (CURRENCY.test(unit)) return value < 0 ? `-${unit}${body.replace('-', '')}` : `${unit}${body}`;
  if (unit === '%') return `${body}%`;
  return `${body} ${unit}`;
}

/** Signed change in the unit the model gave: "+12%", "-$5", "+120". */
export function formatChange(v: number, unit?: string): string {
  const body = formatValue(Math.abs(v), unit);
  return `${v > 0 ? '+' : v < 0 ? '-' : ''}${body}`;
}

/** Round steps (1, 2, 2.5, 5 x 10^n) covering [lo, hi]. */
export function niceTicks(lo: number, hi: number, count = 5): number[] {
  if (!Number.isFinite(lo) || !Number.isFinite(hi)) return [0, 1];
  // Spans too small for float steps (1e14 to 1e14 + 1) widen like a single value.
  if (lo === hi || (hi - lo) / Math.max(Math.abs(lo), Math.abs(hi)) < 1e-9) { const d = Math.abs(lo) * 0.1 || 1; lo -= d; hi += d; }
  const raw = (hi - lo) / Math.max(1, count);
  const mag = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / mag;
  const step = (norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 2.5 ? 2.5 : norm <= 5 ? 5 : 10) * mag;
  const start = Math.floor(lo / step + 1e-9) * step;
  const end = Math.ceil(hi / step - 1e-9) * step;
  const ticks: number[] = [];
  for (let v = start, i = 0; v <= end + step / 2 && i < 14; v += step, i++) ticks.push(Math.abs(v) < step / 1e6 ? 0 : Number(v.toPrecision(12)));
  const distinct = [...new Set(ticks)];
  return distinct.length >= 2 ? distinct : [lo, hi];
}

/** Domain for values; bars and areas always include zero. */
export function extent(values: number[], zero: boolean): [number, number] {
  if (!values.length) return [0, 1];
  let lo = Math.min(...values), hi = Math.max(...values);
  if (zero) { lo = Math.min(0, lo); hi = Math.max(0, hi); }
  if (lo === hi) { const d = Math.abs(lo) * 0.1 || 1; lo -= d; hi += d; if (zero && values.every(v => v >= 0)) lo = 0; }
  return [lo, hi];
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** UTC date for axis and tooltips: "4 Mar 2026", or with time "4 Mar 14:05". */
export function formatDate(ms: number, withTime = false, span?: number): string {
  const d = new Date(ms);
  const day = d.getUTCDate(), mon = MONTHS[d.getUTCMonth()], yr = d.getUTCFullYear();
  if (withTime) return `${day} ${mon} ${String(d.getUTCHours()).padStart(2, '0')}:${String(d.getUTCMinutes()).padStart(2, '0')}`;
  if (span != null && span > 400 * 86400000 && day === 1) return d.getUTCMonth() === 0 ? String(yr) : `${mon} ${yr}`;
  return `${day} ${mon} ${yr}`;
}

/** Text width estimate for layout without a DOM (DM Sans averages ~0.56em; digits are tabular ~0.6em). */
export const textWidth = (s: string, size: number) => s.length * size * 0.57;

/** Shorten to fit a width, with an ellipsis. */
export function fit(s: string, width: number, size: number): string {
  const max = Math.max(1, Math.floor(width / (size * 0.57)));
  return s.length > max ? `${s.slice(0, Math.max(1, max - 1)).trimEnd()}…` : s;
}
