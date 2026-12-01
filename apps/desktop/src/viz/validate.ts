import { CHART_TYPES, type Cell, type ChartType, type FlowNode, type Highlight, type NormalizedVizSpec, type Series, type ValidationResult, type VizData } from './types';

const MAX_ITEMS = 60;
const MAX_SERIES = 8;
type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj => v !== null && typeof v === 'object' && !Array.isArray(v) ? v as Obj : {};
const arr = (v: unknown): unknown[] => Array.isArray(v) ? v : [];
/** Text is bounded, control characters removed, and typographic dashes replaced for visible copy. */
export function cleanText(v: unknown, max = 160): string {
  return (typeof v === 'string' || typeof v === 'number' ? String(v) : '')
    .replace(/[\u0000-\u001f\u007f]/g, ' ').replace(/[\u2013\u2014]/g, '-').trim().slice(0, max)
    .replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]|[\uFFFE\uFFFF]/g, '\uFFFD');
}
/** Accept model numeric strings, including grouping, currency, percentages and compact suffixes. */
export function toNumber(v: unknown): number | null {
  if (typeof v === 'number') return Number.isFinite(v) && Math.abs(v) <= 1e15 ? v : null;
  if (typeof v !== 'string' || !v.trim()) return null;
  let s = v.trim().replace(/\u2212/g, '-');
  const negative = /^\(.*\)$/.test(s);
  if (negative) s = s.slice(1, -1);
  s = s.replace(/^[\s$€£¥]+/, '').replace(/[,\s]/g, '').replace(/%$/, '');
  const match = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)([kmbt])?$/i.exec(s);
  if (!match) return null;
  const multiplier = ({ k: 1e3, m: 1e6, b: 1e9, t: 1e12 } as Record<string, number>)[match[2]?.toLowerCase()] ?? 1;
  const value = Number(match[1]) * multiplier * (negative ? -1 : 1);
  return Number.isFinite(value) && Math.abs(value) <= 1e15 ? value : null;
}
function typeName(v: unknown): ChartType | 'auto' {
  const s = cleanText(v).toLowerCase().replace(/[ _]+/g, '-');
  const aliases: Record<string, ChartType> = {
    pie: 'donut', doughnut: 'donut', 'comparison-table': 'table', comparison: 'table',
    'big-number-cards': 'big-number', cards: 'big-number', metric: 'big-number', metrics: 'big-number',
    'big-numbers': 'big-number', 'simple-flow': 'flow', 'flow-chart': 'flow', flowchart: 'flow',
    'bar-chart': 'bar', 'line-chart': 'line', 'area-chart': 'area', 'heat-map': 'heatmap',
  };
  return (CHART_TYPES as readonly string[]).includes(s) ? s as ChartType : Object.prototype.hasOwnProperty.call(aliases, s) ? aliases[s] : 'auto';
}
function validDate(v: unknown): string | undefined {
  const s = cleanText(v, 40);
  // Require ISO dates so timezone and browser locale cannot change the layout.
  if (!/^\d{4}-\d{2}-\d{2}(?:T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2}))?$/.test(s)) return undefined;
  const time = Date.parse(s);
  const day = Date.parse(s.slice(0, 10));
  if (!Number.isFinite(time) || !Number.isFinite(day) || new Date(day).toISOString().slice(0, 10) !== s.slice(0, 10)) return undefined;
  return new Date(time).toISOString();
}
function chooseType(data: VizData): ChartType {
  if (data.nodes?.length) return 'flow';
  if (data.metrics?.length) return 'big-number';
  if (data.events?.length) return 'timeline';
  if (data.columns?.length) return 'table';
  if (data.points?.length) return 'scatter';
  if (data.series?.length === 1 && data.labels?.length === 1) return 'big-number';
  const dated = /^(?:\d{4}(?:-\d{2}(?:-\d{2})?)?|(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|Jun(?:e)?|Jul(?:y)?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)(?:\s+\d{4})?|Q[1-4](?:\s+\d{4})?)$/i;
  if (data.labels && data.labels.length > 1 && data.labels.every(x => dated.test(x))) return 'line';
  return 'bar';
}

/** Repairs common model mistakes without inventing missing measurements. Never mutates input. */
export function validateVizSpec(input: unknown): ValidationResult {
  const warnings: string[] = [];
  let parsed = input;
  if (typeof parsed === 'string') {
    try { parsed = JSON.parse(parsed.trim().replace(/^```(?:json)?\s*/i, '').replace(/\s*```$/, '')); }
    catch { parsed = {}; warnings.push('Invalid JSON; rendered an empty chart.'); }
  }
  const root = obj(parsed);
  if (!Object.keys(root).length) warnings.push('Missing spec object; used defaults.');
  let raw = root.data ?? root;
  const requested = typeName(root.type);
  if (root.type && requested === 'auto' && cleanText(root.type).toLowerCase() !== 'auto') warnings.push('Unknown chart type; selected automatically.');
  // Common model shorthand: [{label, value}], numeric arrays, table records, points, events, cards.
  if (Array.isArray(raw)) {
    const records = raw.map(obj);
    if (requested === 'table') {
      const columns = Object.keys(records[0] ?? {}).slice(0, 8);
      raw = { columns, rows: records.map(r => columns.map(k => r[k])) };
    } else if (requested === 'scatter' || records.some(r => 'x' in r && 'y' in r)) raw = { points: raw };
    else if (requested === 'timeline' || requested === 'auto' && records.some(r => 'start' in r)) raw = { events: raw };
    else if (requested === 'big-number') raw = { metrics: raw };
    else if (requested === 'flow') raw = { nodes: raw };
    else if (raw.some(v => typeof v === 'object' && v !== null)) {
      const first = records[0] ?? {};
      const labelKey = ['label', 'name', 'category', 'date', 'x'].find(k => k in first) ?? '';
      const keys = Object.keys(first).filter(k => k !== labelKey && records.some(r => toNumber(r[k]) !== null)).slice(0, MAX_SERIES);
      raw = { labels: records.map((r, i) => r[labelKey] ?? String(i + 1)), series: keys.map(k => ({ name: k, values: records.map(r => r[k]) })) };
    } else raw = { values: raw };
    warnings.push('Expanded data array shorthand.');
  }
  const d = obj(raw);
  const bounded = (v: unknown, limit = MAX_ITEMS): unknown[] => {
    const a = arr(v);
    if (a.length > limit) warnings.push(`Limited data to ${limit} items.`);
    return a.slice(0, limit);
  };
  const numeric = (v: unknown): number | null => {
    const n = toNumber(v);
    if (typeof v === 'string' && n !== null) warnings.push('Converted numeric string.');
    else if (v !== null && v !== undefined && n === null) warnings.push('Invalid measurement kept as missing.');
    return n;
  };
  let labels = bounded(d.labels ?? d.categories).map((v, i) => cleanText(v, 80) || `Item ${i + 1}`);
  let rawSeries = d.series;
  if (rawSeries && !Array.isArray(rawSeries)) {
    const single = obj(rawSeries);
    rawSeries = 'values' in single || 'data' in single ? [single] : Object.entries(single).map(([name, values]) => ({ name, values }));
  } else if (Array.isArray(rawSeries) && rawSeries.some(v => typeof v === 'number' || typeof v === 'string')) {
    rawSeries = [{ name: 'Value', values: rawSeries }];
  }
  if (!rawSeries && (d.values || d.value !== undefined)) rawSeries = [{ name: 'Value', values: d.values ?? [d.value] }];
  let series: Series[] = bounded(rawSeries, MAX_SERIES).map((v, i) => {
    const s = obj(v);
    return { name: cleanText(s.name ?? s.label, 60) || (i ? `Series ${i + 1}` : 'Value'), values: bounded(Array.isArray(v) ? v : s.values ?? s.data).map(numeric) };
  });
  const count = Math.max(labels.length, ...series.map(s => s.values.length), 0);
  if (count && (labels.length !== count || series.some(s => s.values.length !== count))) warnings.push('Aligned labels and series; missing measurements stay null.');
  labels = Array.from({ length: count }, (_, i) => labels[i] || `Item ${i + 1}`);
  series = series.map(s => ({ ...s, values: Array.from({ length: count }, (_, i) => s.values[i] ?? null) }));
  const data: VizData = {};
  if (count) { data.labels = labels; data.series = series; }
  if (d.points) data.points = bounded(d.points).flatMap((v, i) => {
    const p = obj(v);
    const a = Array.isArray(v) ? v : [p.x, p.y];
    const x = numeric(a[0]), y = numeric(a[1]);
    if (x === null || y === null) { warnings.push('Dropped a point with missing coordinates.'); return []; }
    return [{ x, y, label: cleanText(p.label ?? p.name, 80) || `Point ${i + 1}`, series: cleanText(p.series, 60) || 'Value' }];
  });
  if (d.columns || d.rows) {
    const rows = bounded(d.rows).map(v => bounded(v, 8).map((cell): Cell => {
      if (cell === null || cell === undefined) return null;
      if (typeof cell === 'number') return toNumber(cell);
      return cleanText(cell, 160);
    }));
    const columns = bounded(d.columns, 8).map(v => cleanText(v, 80));
    const size = Math.max(columns.length, ...rows.map(r => r.length), 0);
    data.columns = Array.from({ length: size }, (_, i) => columns[i] || `Column ${i + 1}`);
    data.rows = rows.map(row => Array.from({ length: size }, (_, i) => row[i] ?? null));
  }
  if (d.events) data.events = bounded(d.events).flatMap((v, i) => {
    const event = obj(v), start = validDate(event.start ?? event.date);
    if (!start) { warnings.push('Dropped an event without a valid ISO date.'); return []; }
    let end = validDate(event.end);
    if (event.end && !end) warnings.push('Removed invalid event end date.');
    if (end && end < start) { end = start; warnings.push('Clamped reversed event dates.'); }
    return [{ label: cleanText(event.label ?? event.name, 100) || `Event ${i + 1}`, start, ...(end ? { end } : {}), ...(event.detail ? { detail: cleanText(event.detail) } : {}) }];
  });
  if (d.metrics || d.cards) data.metrics = bounded(d.metrics ?? d.cards, 12).map((v, i) => {
    const m = obj(v), change = numeric(m.change);
    return { label: cleanText(m.label ?? m.name, 80) || `Metric ${i + 1}`, value: numeric(m.value), ...(m.unit ? { unit: cleanText(m.unit, 24) } : {}), ...(change !== null ? { change } : {}) };
  });
  if (d.nodes) {
    const seen = new Set<string>();
    data.nodes = bounded(d.nodes, 16).map((v, i): FlowNode => {
      const n = obj(v);
      let id = cleanText(n.id, 60) || `step-${i + 1}`;
      if (seen.has(id)) {
        const base = id.slice(0, 54);
        let suffix = i + 1;
        while (seen.has(id)) id = `${base}-${suffix++}`;
        warnings.push('Renamed duplicate flow node.');
      }
      seen.add(id);
      return { id, label: cleanText(n.label ?? n.name ?? (typeof v === 'string' ? v : ''), 80) || `Step ${i + 1}`, ...(n.detail ? { detail: cleanText(n.detail, 120) } : {}) };
    });
    data.links = bounded(d.links ?? d.edges, 32).flatMap(v => {
      const l = obj(v), from = cleanText(l.from ?? l.source, 60), to = cleanText(l.to ?? l.target, 60);
      if (!seen.has(from) || !seen.has(to) || from === to) { warnings.push('Dropped a flow link with invalid endpoints.'); return []; }
      return [{ from, to, ...(l.label ? { label: cleanText(l.label, 60) } : {}) }];
    });
  }
  const type = requested === 'auto' ? chooseType(data) : requested;
  if (type === 'scatter' && !data.points?.length && series.length >= 2) {
    data.points = labels.flatMap((label, i) => {
      const x = series[0].values[i], y = series[1].values[i];
      return x === null || y === null ? [] : [{ x, y, label, series: 'Value' }];
    });
    warnings.push('Used the first two series as scatter coordinates.');
  }
  if (type === 'big-number' && !data.metrics?.length && series.length) {
    data.metrics = labels.slice(0, 12).map((label, i) => ({ label, value: series[0].values[i] }));
  }
  if (type === 'donut' && series.length) {
    if (series.length > 1) warnings.push('Donut uses the first series.');
    data.series = [series[0]];
    data.series[0] = { ...series[0], values: series[0].values.map(v => {
      if (v !== null && v < 0) { warnings.push('Negative donut value kept as missing.'); return null; }
      return v;
    }) };
  }
  const highlights: Highlight[] = bounded(root.highlights, 5).flatMap(v => {
    if (typeof v === 'string') return [{ text: cleanText(v) }];
    const h = obj(v), text = cleanText(h.text ?? h.note ?? h.label);
    if (!text) return [];
    const index = toNumber(h.index);
    return [{ text, ...(h.label !== undefined ? { label: cleanText(h.label, 100) } : {}), ...(index !== null && index >= 0 && Number.isInteger(index) ? { index } : {}), ...(h.series ? { series: cleanText(h.series, 60) } : {}) }];
  });
  // A normalized object is intentionally safe to revalidate at every public boundary.
  const spec: NormalizedVizSpec = {
    type, title: cleanText(root.title, 180) || 'Data overview', data, highlights,
    ...(root.subtitle ? { subtitle: cleanText(root.subtitle, 240) } : {}),
    ...(root.units ?? root.unit ? { units: cleanText(root.units ?? root.unit, 24) } : {}),
    ...(root.sourceNote ?? root.source_note ?? root.source ? { sourceNote: cleanText(root.sourceNote ?? root.source_note ?? root.source, 320) } : {}),
  };
  return { spec, warnings: [...new Set(warnings)] };
}
