/**
 * The ```chart block Tug writes: small JSON, validated here into a shape the
 * SVG renderer can draw. Anything odd is rejected, and the thread shows the
 * source instead of a wrong picture.
 *
 *   { "type": "bar", "title": "Monthly cost", "y": { "unit": "$" },
 *     "labels": ["Jan", "Feb"], "series": [{ "name": "Cloud", "data": [12, 18] }] }
 *
 * Shorthand for one series: "data": [{ "label": "Jan", "value": 12 }] or { "Jan": 12 }.
 * Scatter: "series": [{ "name": "Runs", "data": [[x, y], ...] }].
 */
import { LIMITS } from './segments';

export type ChartType = 'bar' | 'line' | 'area' | 'pie' | 'donut' | 'scatter';
export type Series = { name: string; values: (number | null)[] };
export type PointSeries = { name: string; points: [number, number][] };

export type ChartSpec = {
  type: ChartType;
  title?: string;
  xLabel?: string;
  yLabel?: string;
  /** Short unit: a currency sign goes before the number, anything else after it. */
  unit?: string;
  stacked: boolean;
  horizontal: boolean;
  labels: string[];
  series: Series[];
  points: PointSeries[];
};

export class ChartSpecError extends Error {}

const TYPES: ChartType[] = ['bar', 'line', 'area', 'pie', 'donut', 'scatter'];
const MAX_SERIES = 8;
const MAX_POINTS = 500;
const MAX_TEXT = 80;

const isRecord = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v);
const text = (v: unknown, max = MAX_TEXT): string | undefined => {
  if (typeof v === 'number' && Number.isFinite(v)) return String(v);
  if (typeof v !== 'string') return undefined;
  const t = v.replace(/[\u0000-\u001f]/g, ' ').trim();
  return t ? t.slice(0, max) : undefined;
};
/** Numbers past 1e15 are not chart data; they would only break the axis math. */
const num = (v: unknown): number | null => {
  const n = typeof v === 'number' ? v : typeof v === 'string' && v.trim() ? Number(v.replace(/[,_$€£%\s]/g, '')) : NaN;
  return Number.isFinite(n) && Math.abs(n) < 1e15 ? n : null;
};

export function parseChartSpec(source: string): ChartSpec {
  if (source.length > LIMITS.chart) throw new ChartSpecError('This chart is too large to draw.');
  let raw: unknown;
  try { raw = JSON.parse(source); } catch { throw new ChartSpecError('This chart is not valid JSON.'); }
  if (!isRecord(raw)) throw new ChartSpecError('A chart needs a JSON object.');

  const type = String(raw.type ?? raw.kind ?? 'bar').toLowerCase() as ChartType;
  if (!TYPES.includes(type)) throw new ChartSpecError(`Unknown chart type ${text(raw.type) ?? ''}.`.replace(' .', '.'));
  const x = isRecord(raw.x) ? raw.x : isRecord(raw.xAxis) ? raw.xAxis : {};
  const y = isRecord(raw.y) ? raw.y : isRecord(raw.yAxis) ? raw.yAxis : {};
  const spec: ChartSpec = {
    type,
    title: text(raw.title, 120),
    xLabel: text(x.label ?? raw.xLabel),
    yLabel: text(y.label ?? raw.yLabel),
    unit: text(y.unit ?? raw.unit, 6),
    stacked: raw.stacked === true,
    horizontal: raw.horizontal === true,
    labels: [],
    series: [],
    points: [],
  };

  if (type === 'scatter') {
    const list = Array.isArray(raw.series) ? raw.series : [];
    for (const s of list.slice(0, MAX_SERIES)) {
      if (!isRecord(s) || !Array.isArray(s.data)) continue;
      const points: [number, number][] = [];
      for (const p of s.data.slice(0, MAX_POINTS)) {
        const px = Array.isArray(p) ? num(p[0]) : isRecord(p) ? num(p.x) : null;
        const py = Array.isArray(p) ? num(p[1]) : isRecord(p) ? num(p.y) : null;
        if (px != null && py != null) points.push([px, py]);
      }
      if (points.length) spec.points.push({ name: text(s.name) ?? `Series ${spec.points.length + 1}`, points });
    }
    if (!spec.points.length) throw new ChartSpecError('This scatter chart has no points.');
    return spec;
  }

  // One-series shorthands.
  if (!raw.series && raw.data != null) {
    if (Array.isArray(raw.data) && raw.data.every(isRecord)) {
      const rows = (raw.data as Record<string, unknown>[]).slice(0, MAX_POINTS);
      spec.labels = rows.map((r, i) => text(r.label ?? r.name ?? r.x) ?? String(i + 1));
      spec.series = [{ name: text(raw.name) ?? spec.title ?? 'Value', values: rows.map(r => num(r.value ?? r.y)) }];
    } else if (isRecord(raw.data)) {
      const entries = Object.entries(raw.data).slice(0, MAX_POINTS);
      spec.labels = entries.map(([k]) => text(k) ?? '');
      spec.series = [{ name: text(raw.name) ?? spec.title ?? 'Value', values: entries.map(([, v]) => num(v)) }];
    } else if (Array.isArray(raw.data)) {
      spec.series = [{ name: text(raw.name) ?? spec.title ?? 'Value', values: raw.data.slice(0, MAX_POINTS).map(num) }];
    }
  } else if (Array.isArray(raw.series)) {
    for (const s of raw.series.slice(0, MAX_SERIES)) {
      if (Array.isArray(s)) { spec.series.push({ name: `Series ${spec.series.length + 1}`, values: s.slice(0, MAX_POINTS).map(num) }); continue; }
      // Models write the numbers as data, values or y; all mean the same.
      const values = isRecord(s) ? [s.data, s.values, s.y].find(Array.isArray) as unknown[] | undefined : undefined;
      if (!isRecord(s) || !values) continue;
      spec.series.push({ name: text(s.name ?? s.label) ?? `Series ${spec.series.length + 1}`, values: values.slice(0, MAX_POINTS).map(num) });
    }
  }
  // Category names: labels, categories, or "x" written as a plain list.
  const labels = [raw.labels, x.categories, raw.categories, raw.x, x.labels].find(Array.isArray) as unknown[] | undefined ?? null;
  if (labels) spec.labels = labels.slice(0, MAX_POINTS).map((l, i) => text(l) ?? String(i + 1));

  const length = Math.max(spec.labels.length, ...spec.series.map(s => s.values.length), 0);
  if (!spec.series.length || !spec.series.some(s => s.values.some(v => v != null))) throw new ChartSpecError('This chart has no numbers.');
  while (spec.labels.length < length) spec.labels.push(String(spec.labels.length + 1));
  spec.series = spec.series.map(s => ({ ...s, values: Array.from({ length }, (_, i) => s.values[i] ?? null) }));

  // Stacking hides negative values, so a stack with any draws side by side instead.
  if (spec.stacked && spec.series.some(s => s.values.some(v => v != null && v < 0))) spec.stacked = false;
  if (type === 'pie' || type === 'donut') {
    spec.series = spec.series.slice(0, 1);
    if (spec.series[0].values.some(v => v != null && v < 0)) throw new ChartSpecError('A pie chart cannot show negative numbers.');
    if (!spec.series[0].values.some(v => (v ?? 0) > 0)) throw new ChartSpecError('This pie chart has nothing to show.');
  }
  return spec;
}

/** Nice round axis ticks that cover [min, max]. */
export function niceTicks(min: number, max: number, count = 5): number[] {
  if (!Number.isFinite(min) || !Number.isFinite(max)) return [0, 1];
  if (min === max) { if (min === 0) return [0, 1]; const pad = Math.abs(min) * 0.1; min -= pad; max += pad; }
  const span = max - min;
  const raw = span / Math.max(1, count);
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map(m => m * mag).find(s => s >= raw) ?? 10 * mag;
  if (!Number.isFinite(span) || !Number.isFinite(step) || step <= 0) return [0, 1];
  const start = Math.floor(min / step) * step;
  const ticks: number[] = [];
  for (let v = start; v <= max + step * 0.5 && ticks.length < 50; v += step) ticks.push(Number(v.toFixed(10)));
  if (ticks[ticks.length - 1] < max) ticks.push(Number((ticks[ticks.length - 1] + step).toFixed(10)));
  return ticks;
}

const CURRENCY = /^[$€£¥₹]$/;

/** 1234567 -> 1.2M, with the unit on the right side. Tabular figures come from CSS. */
export function formatValue(value: number, unit?: string, compact = false): string {
  const abs = Math.abs(value);
  let body: string;
  if (compact && abs >= 1e9) body = `${trim(value / 1e9)}B`;
  else if (compact && abs >= 1e6) body = `${trim(value / 1e6)}M`;
  else if (compact && abs >= 1e4) body = `${trim(value / 1e3)}k`;
  else body = value.toLocaleString('en-US', { maximumFractionDigits: abs < 1 && abs > 0 ? 3 : abs < 100 ? 2 : 0 });
  if (!unit) return body;
  if (CURRENCY.test(unit)) return value < 0 ? `-${unit}${body.replace('-', '')}` : `${unit}${body}`;
  return unit === '%' ? `${body}%` : `${body} ${unit}`;
}
const trim = (v: number) => v.toFixed(Math.abs(v) >= 100 ? 0 : 1).replace(/\.0$/, '');
