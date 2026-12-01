/**
 * Loose model JSON in, one VisualSpec out (or plain reasons it cannot be drawn).
 *
 * Small local models write charts many ways. This accepts the Tug ```chart
 * shape, the older viz shape ({type, data: {...}, units}), Chart.js shape
 * ({data: {labels, datasets}}), rows of records, label->value maps and common
 * aliases. Every repair is listed in `warnings`.
 *
 * The one rule: never invent data. A value that is missing or not a number
 * stays null (a gap). Labels can be numbered; values are never filled in.
 */
import { KINDS, LIMITS, type Cell, type Column, type FlowEdge, type FlowNode, type Kind, type MapValue, type Metric, type NormalizeResult, type Point, type Series, type TimelineEvent, type VisualSpec } from './spec';
import { usState } from './us-tiles';

type Rec = Record<string, unknown>;
const isRec = (v: unknown): v is Rec => !!v && typeof v === 'object' && !Array.isArray(v);
const arr = (v: unknown): unknown[] | undefined => Array.isArray(v) ? v : undefined;
const first = <T>(...vs: (T | undefined)[]) => vs.find(v => v !== undefined);

/** Visible text: control characters out, em and en dashes become plain hyphens, bounded. */
export function cleanText(v: unknown, max = LIMITS.text): string | undefined {
  if (typeof v === 'number' && Number.isFinite(v)) return String(v);
  if (typeof v !== 'string') return undefined;
  const t = v.replace(/[\u0000-\u001f\u007f]/g, ' ').replace(/[\u2012-\u2015\u2212]/g, '-').replace(/\s+/g, ' ').trim();
  if (!t) return undefined;
  return t.length > max ? `${t.slice(0, max - 1).trimEnd()}…` : t;
}

const CURRENCY_CODES: Record<string, string> = { usd: '$', eur: '€', gbp: '£', jpy: '¥', inr: '₹', dollars: '$', dollar: '$', euros: '€', euro: '€' };
const PERCENT_WORDS = new Set(['%', 'percent', 'pct', 'percentage']);

/**
 * A number as a model writes it, read strictly.
 *   "$1,240" 1240, "1.5k" 1500, "2.3M" 2300000, "24%" 24, "(200)" -200, "-$5" -5, "12 USD" 12.
 * Refused (null), because a wrong guess draws a wrong picture:
 *   "5m" / "5 m" (minutes or metres, not millions), "1,5" (a decimal comma), "12$34", "about 5", "n/a".
 * Magnitude suffixes are K/k, M, B or bn, T, written right after the digits. Past 1e15 is not chart data.
 */
export function parseNumber(v: unknown): number | null {
  return readNumber(v)?.n ?? null;
}

const NUM = /^\(?([+-])?\s*([$€£¥₹])?\s*([+-])?((?:\d{1,3}(?:,\d{3})+|\d+(?:_\d{3})*)(?:\.\d+)?|\.\d+)(?:e([+-]?\d+))?(K|k|M|B|bn|T)?\s*(%|[$€£¥₹]|usd|eur|gbp|jpy|inr)?\)?$/i;
const SUFFIX: Record<string, number> = { K: 1e3, k: 1e3, M: 1e6, B: 1e9, bn: 1e9, T: 1e12 };

/** parseNumber plus whether a K/M/B suffix was expanded (so the caller can say so). */
export function readNumber(v: unknown): { n: number; suffix: boolean } | null {
  if (typeof v === 'number') return Number.isFinite(v) && Math.abs(v) < 1e15 ? { n: v, suffix: false } : null;
  if (typeof v !== 'string') return null;
  const s = v.trim().replace(/[\u2212\u2012-\u2015]/g, '-');
  if (!s || s.length > 40) return null;
  const paren = /^\(.*\)$/.test(s);
  const m = NUM.exec(s);
  if (!m) return null;
  // The case-insensitive flag must not let "m" (minutes, metres) or "b" (bits, bytes) through as magnitudes.
  const suf = m[6] && /^bn$/i.test(m[6]) ? 'bn' : m[6];
  if (suf && !(suf in SUFFIX)) return null;
  if (m[1] && m[3]) return null;
  const neg = paren || m[1] === '-' || m[3] === '-';
  const n = Number(m[4].replace(/[,_]/g, '')) * (m[5] ? 10 ** Number(m[5]) : 1) * (suf ? SUFFIX[suf] : 1) * (neg ? -1 : 1);
  return Number.isFinite(n) && Math.abs(n) < 1e15 ? { n, suffix: !!suf } : null;
}

/** "USD" -> "$", "percent" -> "%", "ms" stays. */
export function cleanUnit(v: unknown): string | undefined {
  const t = cleanText(v, 12);
  if (!t) return undefined;
  const low = t.toLowerCase();
  if (CURRENCY_CODES[low]) return CURRENCY_CODES[low];
  if (PERCENT_WORDS.has(low)) return '%';
  return t;
}

/** A unit the values carried themselves, when every string value agrees ("$12", "$18" -> "$"). */
function impliedUnit(values: unknown[]): string | undefined {
  const strs = values.filter((v): v is string => typeof v === 'string' && v.trim() !== '');
  if (!strs.length || strs.length !== values.filter(v => v != null).length) return undefined;
  const signs = new Set(strs.map(x => /([$€£¥₹])/.exec(x)?.[1] ?? ''));
  const sign = [...signs][0];
  if (signs.size === 1 && sign) return sign;
  if (strs.every(s => /%\s*$/.test(s))) return '%';
  return undefined;
}

const TYPE_ALIASES: Record<string, { kind: Kind; horizontal?: boolean; stacked?: boolean }> = {
  bar: { kind: 'bar' }, bars: { kind: 'bar' }, column: { kind: 'bar' }, columns: { kind: 'bar' }, histogram: { kind: 'bar' },
  'horizontal-bar': { kind: 'bar', horizontal: true }, horizontalbar: { kind: 'bar', horizontal: true }, hbar: { kind: 'bar', horizontal: true }, barh: { kind: 'bar', horizontal: true },
  'stacked-bar': { kind: 'bar', stacked: true }, stackedbar: { kind: 'bar', stacked: true }, 'stacked-area': { kind: 'area', stacked: true },
  line: { kind: 'line' }, lines: { kind: 'line' }, trend: { kind: 'line' }, 'time-series': { kind: 'line' }, timeseries: { kind: 'line' }, sparkline: { kind: 'line' },
  area: { kind: 'area' },
  scatter: { kind: 'scatter' }, bubble: { kind: 'scatter' }, points: { kind: 'scatter' }, dot: { kind: 'scatter' },
  pie: { kind: 'pie' }, donut: { kind: 'donut' }, doughnut: { kind: 'donut' }, ring: { kind: 'donut' },
  heatmap: { kind: 'heatmap' }, 'heat-map': { kind: 'heatmap' }, matrix: { kind: 'heatmap' }, grid: { kind: 'heatmap' },
  table: { kind: 'table' }, comparison: { kind: 'table' }, compare: { kind: 'table' },
  kpi: { kind: 'kpi' }, kpis: { kind: 'kpi' }, 'big-number': { kind: 'kpi' }, bignumber: { kind: 'kpi' }, stat: { kind: 'kpi' }, stats: { kind: 'kpi' }, metric: { kind: 'kpi' }, metrics: { kind: 'kpi' }, number: { kind: 'kpi' }, numbers: { kind: 'kpi' }, tiles: { kind: 'kpi' }, scorecard: { kind: 'kpi' },
  timeline: { kind: 'timeline' }, gantt: { kind: 'timeline' }, schedule: { kind: 'timeline' }, roadmap: { kind: 'timeline' },
  flow: { kind: 'flow' }, flowchart: { kind: 'flow' }, diagram: { kind: 'flow' }, process: { kind: 'flow' }, graph: { kind: 'flow' }, dag: { kind: 'flow' }, pipeline: { kind: 'flow' }, steps: { kind: 'flow' },
  map: { kind: 'map' }, choropleth: { kind: 'map' }, 'us-map': { kind: 'map' }, 'state-map': { kind: 'map' }, tilemap: { kind: 'map' },
};

/** The data keys the older viz shape nested under `data`, and Chart.js keys. */
const NESTED_KEYS = ['labels', 'series', 'points', 'columns', 'rows', 'events', 'metrics', 'nodes', 'links', 'edges', 'datasets', 'values', 'cells', 'states', 'regions'];

/** Main entry: a fence body (string) or already-parsed JSON. */
export function normalizeVisual(input: unknown): NormalizeResult {
  const warnings: string[] = [];
  let raw: unknown = input;
  if (typeof input === 'string') {
    if (input.length > LIMITS.source) return { ok: false, errors: ['This chart is too large to draw.'] };
    const parsed = parseLooseJson(input);
    if (parsed.error) return { ok: false, errors: [parsed.error] };
    raw = parsed.value;
    if (parsed.repaired) warnings.push(parsed.repaired);
  }
  // {"chart": {...}} / {"visual": {...}} / [ {...} ]
  if (Array.isArray(raw) && raw.length && isRec(raw[0]) && ('type' in raw[0] || 'kind' in raw[0])) raw = raw[0];
  if (isRec(raw)) for (const k of ['chart', 'visual', 'viz', 'spec', 'visualization']) if (isRec(raw[k]) && !raw.type && !raw.kind) { raw = raw[k]; break; }
  if (Array.isArray(raw) && raw.every(isRec)) raw = { data: raw };
  if (!isRec(raw)) return { ok: false, errors: ['A chart needs a JSON object.'] };
  const r: Rec = { ...raw };
  // Older viz and Chart.js shapes nest the data: lift it up.
  if (isRec(r.data) && NESTED_KEYS.some(k => k in (r.data as Rec))) { Object.assign(r, r.data as Rec); delete r.data; }
  if (isRec(r.options) && isRec((r.options as Rec).plugins)) { const t = ((r.options as Rec).plugins as Rec).title; if (isRec(t) && !r.title) r.title = t.text; }

  const typeWord = String(first(r.type, r.kind, r.chart, r.chartType, r.mark) ?? '').trim().toLowerCase().replace(/[\s_]+/g, '-');
  let alias = typeWord ? TYPE_ALIASES[typeWord] ?? TYPE_ALIASES[typeWord.replace(/-?(chart|plot|graph)$/, '')] : undefined;
  if (typeWord && !alias && typeWord !== 'auto') {
    const guessed = inferKind(r);
    if (!guessed) return { ok: false, errors: [`Tug cannot draw a "${cleanText(typeWord, 24)}" chart yet. Use one of: ${KINDS.join(', ')}.`] };
    warnings.push(`Drew "${cleanText(typeWord, 24)}" as a ${guessed} chart.`);
    alias = { kind: guessed };
  }
  const kind = alias?.kind ?? inferKind(r);
  if (!kind) return { ok: false, errors: ['This chart has no data Tug can read. Give labels and series, rows, metrics, events or nodes.'] };
  if (!typeWord) warnings.push(`No chart type was given, so Tug picked ${kind}.`);

  const x = isRec(r.x) ? r.x : isRec(r.xAxis) ? r.xAxis : {};
  const y = isRec(r.y) ? r.y : isRec(r.yAxis) ? r.yAxis : {};
  const common = {
    title: cleanText(first(r.title, r.name, r.heading), LIMITS.title),
    subtitle: cleanText(first(r.subtitle, r.takeaway, r.caption, r.description, r.summary), 160),
    unit: cleanUnit(first(y.unit, r.unit, r.units, r.valueUnit, y.units)),
    source: cleanText(first(r.source, r.sourceNote, r.sources, r.from), 160),
    ...(r.estimate === true || r.estimated === true || r.isEstimate === true ? { estimate: true } : {}),
  };
  try {
    const spec = build(kind, r, x, y, common, alias, warnings);
    return { ok: true, spec, warnings };
  } catch (e) {
    if (e instanceof VisualError) return { ok: false, errors: [e.message] };
    throw e;
  }
}

class VisualError extends Error {}
const fail = (m: string): never => { throw new VisualError(m); };

/** JSON with the common small-model slips fixed: fences, comments, trailing commas, single quotes, text around it. */
export function parseLooseJson(text: string): { value?: unknown; error?: string; repaired?: string } {
  const body = text.trim().replace(/^```[\w-]*\s*\n?/, '').replace(/\n?```\s*$/, '').trim();
  try { return { value: JSON.parse(body) }; } catch { /* repair below */ }
  const start = body.search(/[[{]/);
  const end = Math.max(body.lastIndexOf('}'), body.lastIndexOf(']'));
  if (start < 0 || end <= start) return { error: 'This chart is not valid JSON.' };
  let s = body.slice(start, end + 1)
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/(^|[^:"'\\])\/\/[^\n]*/g, '$1')
    .replace(/,\s*([}\]])/g, '$1');
  try { return { value: JSON.parse(s), repaired: 'Fixed small JSON mistakes.' }; } catch { /* next */ }
  // A stray quote before an object in a list (},"{"label"...), seen live. Only before a key, in its own try.
  const unquoted = s.replace(/([,[]\s*)"(\{")/g, '$1$2');
  if (unquoted !== s) try { return { value: JSON.parse(unquoted), repaired: 'Fixed small JSON mistakes.' }; } catch { /* next */ }
  // Single-quoted strings and bare keys.
  s = s.replace(/'([^'\\\n]*)'/g, (_, t: string) => JSON.stringify(t)).replace(/([{,]\s*)([A-Za-z_][\w-]*)\s*:/g, '$1"$2":');
  try { return { value: JSON.parse(s), repaired: 'Fixed small JSON mistakes.' }; } catch { /* last */ }
  // An unclosed object at the end of a reply: close what is open.
  const closed = closeBrackets(s);
  if (closed) try { return { value: JSON.parse(closed), repaired: 'The chart JSON was cut off; Tug closed it and drew what was there.' }; } catch { /* give up */ }
  return { error: 'This chart is not valid JSON.' };
}

function closeBrackets(s: string): string | null {
  const stack: string[] = [];
  let inStr = false, esc = false;
  for (const ch of s) {
    if (inStr) { if (esc) esc = false; else if (ch === '\\') esc = true; else if (ch === '"') inStr = false; continue; }
    if (ch === '"') inStr = true; else if (ch === '{' || ch === '[') stack.push(ch); else if (ch === '}' || ch === ']') stack.pop();
  }
  if (!stack.length || inStr) return null;
  return s.replace(/,\s*$/, '') + stack.reverse().map(c => c === '{' ? '}' : ']').join('');
}

/** The chart a payload most likely is, from its keys alone. */
function inferKind(r: Rec): Kind | null {
  if (arr(r.metrics) || arr(r.kpis) || arr(r.stats)) return 'kpi';
  if (arr(r.events) || arr(r.milestones)) return 'timeline';
  if (arr(r.nodes) || arr(r.edges) || arr(r.links)) return 'flow';
  if (r.region || arr(r.states) || isRec(r.states)) return 'map';
  if (arr(r.points)) return 'scatter';
  if (arr(r.columns) && arr(r.rows)) {
    const rows = arr(r.rows)!;
    const vals = arr(r.values);
    if (vals && vals.every(Array.isArray)) return 'heatmap';
    return rows.length && rows.every(Array.isArray) ? 'table' : 'heatmap';
  }
  if (arr(r.cells)) return 'heatmap';
  if (arr(r.series) || arr(r.datasets) || arr(r.labels) || r.data != null || arr(r.values)) {
    const labels = (arr(r.labels) ?? []).map(l => String(l));
    return labels.length >= 4 && labels.every(looksTemporal) ? 'line' : 'bar';
  }
  return null;
}

const MONTHS = /^(jan|feb|mar|apr|may|jun|jul|aug|sep|sept|oct|nov|dec)[a-z]*\.?(\s+'?\d{2,4})?$/i;
export function looksTemporal(label: string): boolean {
  const t = label.trim();
  return /^\d{4}(-\d{2}(-\d{2})?)?$/.test(t) || /^(q[1-4]|h[12])[\s-]*'?\d{2,4}$/i.test(t) || /^\d{4}[\s-]*(q[1-4]|h[12])$/i.test(t) || MONTHS.test(t) || /^(week|wk|day|month)\s*\d+$/i.test(t) || /^\d{1,2}:\d{2}$/.test(t) || /^(mon|tue|wed|thu|fri|sat|sun)[a-z]*$/i.test(t);
}

type Common = { title?: string; subtitle?: string; unit?: string; source?: string; estimate?: boolean };

function build(kind: Kind, r: Rec, x: Rec, y: Rec, common: Common, alias: { horizontal?: boolean; stacked?: boolean } | undefined, w: string[]): VisualSpec {
  switch (kind) {
    case 'bar': case 'line': case 'area': return cartesian(kind, r, x, y, common, alias, w);
    case 'pie': case 'donut': {
      const c = cartesian('bar', r, x, y, common, undefined, w);
      if (c.series.length > 1) w.push(`A ${kind} chart shows one series; Tug drew "${c.series[0].name}" only.`);
      const values = c.series[0].values.map(v => v);
      if (values.some(v => v != null && v < 0)) fail(`A ${kind} chart cannot show negative numbers. Use a bar chart.`);
      if (!values.some(v => (v ?? 0) > 0)) fail(`This ${kind} chart has nothing above zero to show.`);
      return { kind, ...common, unit: c.unit, labels: uniqueNames(c.labels), values };
    }
    case 'scatter': return scatter(r, x, y, common, w);
    case 'heatmap': return heatmap(r, common, w);
    case 'table': return table(r, common, w);
    case 'kpi': return kpi(r, common, w);
    case 'timeline': return timeline(r, common, w);
    case 'flow': return flow(r, common, w);
    case 'map': return map(r, common, w);
  }
}

/** Two series with exactly the same numbers draw on top of each other: say so (seen live from a 4B model). */
function identicalSeries(list: { name: string; key: string }[], w: string[]) {
  const seen = new Map<string, string>();
  for (const s of list) {
    const prev = seen.get(s.key);
    if (prev != null && prev !== s.name) { w.push(`"${cleanText(s.name, 30)}" has exactly the same numbers as "${cleanText(prev, 30)}", so the two draw on top of each other.`); continue; }
    seen.set(s.key, s.name);
  }
}

/** Names made unique against every name already used ("x", "x", "x 2" -> "x", "x 3", "x 2"). */
export function uniqueNames(names: string[]): string[] {
  const used = new Set<string>();
  const firstPass = new Set(names);
  return names.map(n => {
    if (!used.has(n)) { used.add(n); return n; }
    let k = 2;
    while (used.has(`${n} ${k}`) || firstPass.has(`${n} ${k}`)) k++;
    used.add(`${n} ${k}`);
    return `${n} ${k}`;
  });
}

function cartesian(kind: 'bar' | 'line' | 'area', r: Rec, x: Rec, y: Rec, common: Common, alias: { horizontal?: boolean; stacked?: boolean } | undefined, w: string[]) {
  let labels: string[] = [];
  const series: Series[] = [];
  const rawValues: unknown[] = [];
  let cut = 0;
  let placedByLabel = false;
  const name = (s: Rec, i: number) => cleanText(first(s.name, s.label, s.title, s.key)) ?? (common.title && i === 0 ? common.title : `Series ${i + 1}`);
  const pushSeries = (n: string, vals: unknown[]) => {
    rawValues.push(...vals);
    if (vals.length > LIMITS.categories) cut = Math.max(cut, vals.length);
    series.push({ name: n, values: vals.slice(0, LIMITS.categories).map(parseNumber) });
  };
  const recLabel = (v: Rec) => cleanText(first(v.label, v.x, v.name, v.category, v.month, v.date));
  // {"name": "reading", "data": 34}: one named value (seen live from a 4B model for a donut).
  const recValue = (v: Rec) => first(v.value, v.y, v.count, v.amount, typeof v.data === 'number' || typeof v.data === 'string' ? v.data : undefined);

  const seriesList = first(arr(r.series), arr(r.datasets));
  if (seriesList) {
    const scalar = (v: unknown) => typeof v === 'number' || typeof v === 'string' || v === null;
    const bare = (v: unknown) => isRec(v) && recValue(v) !== undefined && !first(arr(v.data), arr(v.values), arr(v.y), arr(v.points));
    const named = seriesList.length > 0 && seriesList.every(v => bare(v) && !!cleanText(first((v as Rec).label, (v as Rec).name)));
    if (seriesList.length && seriesList.every(scalar)) pushSeries(common.title ?? 'Value', seriesList);
    else if (seriesList.length && seriesList.every(bare)) {
      // [{label, value}] written straight into "series": one series, each item a named value.
      const rows = seriesList as Rec[];
      labels = rows.map((v, j) => recLabel(v) ?? String(j + 1));
      pushSeries(common.title ?? 'Value', rows.map(recValue));
      if (named) placedByLabel = true;
    } else {
      if (seriesList.some(bare)) fail('This chart mixes two ways of writing series. Write every series as {"name": ..., "data": [...]}.');
      const recordSeries = seriesList.filter(s => isRec(s) && (first(arr(s.data), arr(s.values), arr(s.y)) ?? []).some(isRec));
      if (recordSeries.length) {
        // Series of [{label, value}]: place every value by its label, never by position.
        if (recordSeries.length !== seriesList.length) fail('Some series give labels with each value and some do not. Write them all the same way.');
        if ((recordSeries as Rec[]).some(s => (first(arr(s.data), arr(s.values), arr(s.y)) ?? []).some(v => !isRec(v)))) fail('A series mixes plain numbers with {"label", "value"} pairs. Write every value the same way.');
        placedByLabel = true;
        const index = new Map<string, number>();
        const rowsOf = (s: Rec) => (first(arr(s.data), arr(s.values), arr(s.y)) ?? []).filter(isRec) as Rec[];
        for (const s of recordSeries as Rec[]) for (const v of rowsOf(s)) { const l = recLabel(v); if (l && !index.has(l)) index.set(l, index.size); }
        if (index.size > LIMITS.categories) { w.push(`Showed the first ${LIMITS.categories} of ${index.size} labels.`); }
        labels = [...index.keys()].slice(0, LIMITS.categories);
        let unlabeled = 0, twice = 0;
        (recordSeries as Rec[]).forEach((s, i) => {
          const vals: unknown[] = Array(labels.length).fill(null);
          const filled = new Set<number>();
          for (const v of rowsOf(s)) {
            const l = recLabel(v); const at = l ? index.get(l) : undefined;
            if (at == null) { unlabeled++; continue; }
            if (filled.has(at)) { twice++; continue; } // keep the first, as heatmaps and maps do
            filled.add(at);
            if (at < labels.length) vals[at] = recValue(v);
          }
          pushSeries(name(s, i), vals);
        });
        if (unlabeled) w.push(`${unlabeled} value${unlabeled === 1 ? ' had' : 's had'} no label and ${unlabeled === 1 ? 'was' : 'were'} left out.`);
        if (twice) w.push(`${twice} label${twice === 1 ? ' was' : 's were'} given twice in one series; Tug kept the first value.`);
      } else {
        const unread: string[] = [];
        seriesList.forEach((s, i) => {
          if (Array.isArray(s)) return pushSeries(`Series ${i + 1}`, s);
          if (!isRec(s)) { unread.push(`Series ${i + 1}`); return; }
          const vals = first(arr(s.data), arr(s.values), arr(s.y), arr(s.points));
          if (vals) pushSeries(name(s, i), vals); else unread.push(name(s, i));
        });
        if (unread.length) w.push(`${unread.slice(0, 3).map(n => `"${n}"`).join(', ')} had no list of numbers and ${unread.length === 1 ? 'was' : 'were'} left out.`);
      }
    }
  } else if (r.data != null || arr(r.values)) {
    const d = r.data ?? r.values;
    if (Array.isArray(d) && d.length && d.every(isRec)) {
      // Rows of records: [{month: "Jan", cloud: 12, local: 3}] or [{label, value}].
      if (d.length > LIMITS.categories) w.push(`Showed the first ${LIMITS.categories} of ${d.length} rows.`);
      const rows = (d as Rec[]).slice(0, LIMITS.categories);
      const keys = [...new Set(rows.flatMap(row => Object.keys(row)))];
      const labelKey = keys.find(k => /^(label|name|x|category|month|year|date|day|period|item|option|group|key)$/i.test(k)) ?? keys.find(k => rows.every(row => typeof row[k] === 'string' && parseNumber(row[k]) === null)) ?? keys[0];
      labels = rows.map((row, i) => cleanText(row[labelKey]) ?? String(i + 1));
      const allValueKeys = keys.filter(k => k !== labelKey && rows.some(row => parseNumber(row[k]) !== null));
      if (allValueKeys.length > LIMITS.series) w.push(`Showed the first ${LIMITS.series} of ${allValueKeys.length} series.`);
      const valueKeys = allValueKeys.slice(0, LIMITS.series);
      for (const k of valueKeys) pushSeries(/^(value|y|count|amount|total)$/i.test(k) && valueKeys.length === 1 ? (common.title ?? cleanText(k)!) : cleanText(k)!, rows.map(row => row[k] ?? null));
    } else if (isRec(d)) {
      const all = Object.entries(d);
      if (all.length > LIMITS.categories) w.push(`Showed the first ${LIMITS.categories} of ${all.length} labels.`);
      const entries = all.slice(0, LIMITS.categories);
      if (entries.every(([, v]) => Array.isArray(v))) entries.forEach(([k, v]) => pushSeries(cleanText(k)!, v as unknown[]));
      else { labels = entries.map(([k]) => cleanText(k) ?? ''); pushSeries(cleanText(r.name) ?? common.title ?? 'Value', entries.map(([, v]) => v)); }
    } else if (Array.isArray(d)) {
      if (d.every(Array.isArray)) d.forEach((s, i) => pushSeries(`Series ${i + 1}`, s as unknown[]));
      else pushSeries(cleanText(r.name) ?? common.title ?? 'Value', d);
    }
  }
  const labelList = first(arr(r.labels), arr(x.categories), arr(r.categories), arr(x.labels), arr(x.values), Array.isArray(r.x) ? r.x as unknown[] : undefined);
  if (labelList && placedByLabel) {
    // Values already sit under the labels written with them; a second list must not move them.
    const given = new Set(labelList.map(l => cleanText(l)));
    if (given.size !== labels.length || labels.some(l => !given.has(l))) w.push('Labels were given twice and do not match; Tug used the labels written with each value.');
    else if (labelList.some((l, i) => cleanText(l) !== labels[i])) w.push('Labels were given twice in different orders; Tug kept the order written with the values.');
  } else if (labelList) { if (labelList.length > LIMITS.categories) cut = Math.max(cut, labelList.length); labels = labelList.slice(0, LIMITS.categories).map((l, i) => cleanText(l) ?? String(i + 1)); }
  if (cut) w.push(`Showed the first ${LIMITS.categories} of ${cut} points.`);

  if (!series.length) fail(rawValues.some(v => typeof v === 'number' && Math.abs(v) >= 1e15) ? 'These numbers are too large to draw.' : 'This chart has no numbers.');
  if (series.length > LIMITS.series) { w.push(`Showed the first ${LIMITS.series} of ${series.length} series.`); series.length = LIMITS.series; }
  const nonNumbers = rawValues.filter(v => v != null && v !== '' && parseNumber(v) === null).length;
  if (nonNumbers) w.push(`${nonNumbers} value${nonNumbers === 1 ? ' was' : 's were'} not a plain number and ${nonNumbers === 1 ? 'is' : 'are'} shown as a gap.`);
  const suffixed = rawValues.filter(v => readNumber(v)?.suffix).length;
  if (suffixed) w.push(`${suffixed} value${suffixed === 1 ? ' used' : 's used'} K, M or B and ${suffixed === 1 ? 'was' : 'were'} read as thousands, millions or billions.`);
  const signs = new Set(rawValues.filter((v): v is string => typeof v === 'string').map(v => /([$€£¥₹])/.exec(v)?.[1]).filter(Boolean));
  if (signs.size > 1) w.push(`The values mix currencies (${[...signs].join(' ')}); they are drawn on one axis without converting.`);
  if (!series.some(s => s.values.some(v => v != null))) fail(rawValues.some(v => typeof v === 'number' && Math.abs(v) >= 1e15) ? 'These numbers are too large to draw.' : 'This chart has no numbers.');
  const length = Math.max(labels.length, ...series.map(s => s.values.length));
  if (labels.length < length) { w.push(`${length - labels.length} label${length - labels.length === 1 ? ' was' : 's were'} missing and numbered instead.`); while (labels.length < length) labels.push(String(labels.length + 1)); }
  if (labels.length > length) labels = labels.slice(0, length);
  const short = series.filter(s => s.values.length < length).length;
  if (short) w.push(`${short === 1 ? 'One series was' : `${short} series were`} shorter than the labels; the missing values are gaps, not zeros.`);
  if (kind !== 'bar') identicalSeries(series.filter(s => s.values.some(v => v != null)).map(s => ({ name: s.name, key: JSON.stringify(s.values) })), w);
  const names = uniqueNames(series.map(s => s.name));
  const fixed = series.map((s, k) => ({ name: names[k], values: Array.from({ length }, (_, i) => s.values[i] ?? null) }));

  let stacked = r.stacked === true || r.stack === true || alias?.stacked === true || (isRec(r.options) && r.options.stacked === true);
  if (stacked && fixed.length < 2) stacked = false;
  if (stacked && kind === 'line') stacked = false;
  if (stacked && fixed.some(s => s.values.some(v => v != null && v < 0))) { stacked = false; w.push('Stacking hides negative numbers, so the series are side by side.'); }
  const horizontal = r.horizontal === true || r.orientation === 'horizontal' || alias?.horizontal === true || r.indexAxis === 'y';
  return {
    kind, ...common,
    unit: common.unit ?? impliedUnit(rawValues),
    labels, series: fixed, stacked, horizontal: kind === 'bar' && horizontal,
    xLabel: cleanText(first(x.label, x.title, r.xLabel)), yLabel: cleanText(first(y.label, y.title, r.yLabel)),
    temporal: kind !== 'bar' ? true : labels.length >= 3 && labels.every(looksTemporal),
  };
}

function scatter(r: Rec, x: Rec, y: Rec, common: Common, w: string[]) {
  const points: Point[] = [];
  let dropped = 0;
  const add = (p: unknown, series: string) => {
    if (points.length >= LIMITS.points) { dropped++; return; }
    const px = Array.isArray(p) ? parseNumber(p[0]) : isRec(p) ? parseNumber(first(p.x, p.a)) : null;
    const py = Array.isArray(p) ? parseNumber(p[1]) : isRec(p) ? parseNumber(first(p.y, p.b)) : null;
    if (px == null || py == null) { dropped++; return; }
    const size = isRec(p) ? parseNumber(first(p.size, p.r, p.z)) : Array.isArray(p) ? parseNumber(p[2]) : null;
    points.push({ x: px, y: py, series, label: isRec(p) ? cleanText(first(p.label, p.name)) : Array.isArray(p) && typeof p[2] === 'string' ? cleanText(p[2]) : undefined, ...(size != null && size > 0 ? { size } : {}) });
  };
  const list = first(arr(r.series), arr(r.datasets));
  if (list) list.slice(0, LIMITS.series).forEach((s, i) => { if (isRec(s)) for (const p of first(arr(s.data), arr(s.points), arr(s.values)) ?? []) add(p, cleanText(first(s.name, s.label)) ?? `Series ${i + 1}`); });
  for (const p of first(arr(r.points), arr(r.data)) ?? []) add(p, isRec(p) ? cleanText(first(p.series, p.group)) ?? 'Points' : 'Points');
  if (dropped) w.push(`${dropped} point${dropped === 1 ? ' had' : 's had'} no usable x and y and ${dropped === 1 ? 'was' : 'were'} left out.`);
  if (!points.length) fail('This scatter chart has no points with both x and y.');
  identicalSeries([...new Set(points.map(p => p.series))].map(n => ({ name: n, key: JSON.stringify(points.filter(p => p.series === n).map(p => [p.x, p.y])) })), w);
  return { kind: 'scatter' as const, ...common, points, xLabel: cleanText(first(x.label, x.title, r.xLabel)), yLabel: cleanText(first(y.label, y.title, r.yLabel)), xUnit: cleanUnit(first(x.unit, r.xUnit)) };
}

function heatmap(r: Rec, common: Common, w: string[]) {
  let rows = (arr(r.rows) ?? arr(r.y) ?? []).map((v, i) => cleanText(v) ?? String(i + 1));
  let columns = (first(arr(r.columns), arr(r.cols), arr(r.labels), arr(r.x)) ?? []).map((v, i) => cleanText(v) ?? String(i + 1));
  let values: (number | null)[][] = [];
  const matrix = first(arr(r.values), arr(r.matrix), arr(r.z));
  if (matrix && matrix.every(Array.isArray)) values = (matrix as unknown[][]).map(row => row.map(parseNumber));
  else if (arr(r.series)) { // viz shape: labels are columns, series are rows
    const s = (arr(r.series) as unknown[]).filter(isRec);
    rows = s.map((v, i) => cleanText(first(v.name, v.label)) ?? String(i + 1));
    values = s.map(v => (first(arr(v.values), arr(v.data)) ?? []).map(parseNumber));
  } else if (arr(r.cells) || arr(r.data)) { // [{row, column, value}]
    const cells = (first(arr(r.cells), arr(r.data)) ?? []).filter(isRec);
    const rk = (c: Rec) => cleanText(first(c.row, c.y, c.group)) ?? '';
    const ck = (c: Rec) => cleanText(first(c.column, c.col, c.x, c.label)) ?? '';
    rows = [...new Set(cells.map(rk))]; columns = [...new Set(cells.map(ck))];
    values = rows.map(() => columns.map(() => null));
    let dup = 0;
    const seenCell = new Set<string>();
    for (const c of cells) { const key = `${rk(c)}\u0000${ck(c)}`; if (seenCell.has(key)) { dup++; continue; } seenCell.add(key); values[rows.indexOf(rk(c))][columns.indexOf(ck(c))] = parseNumber(first(c.value, c.v, c.z)); }
    if (dup) w.push(`${dup} cell${dup === 1 ? ' was' : 's were'} given twice; Tug kept the first value.`);
  }
  if (!values.length || !values.some(row => row.some(v => v != null))) fail('This heatmap has no numbers.');
  const width = Math.max(columns.length, ...values.map(row => row.length));
  if (columns.length < width) { w.push('Some columns had no name and are numbered.'); while (columns.length < width) columns.push(String(columns.length + 1)); }
  while (rows.length < values.length) rows.push(String(rows.length + 1));
  if (rows.length > LIMITS.heatRows || columns.length > LIMITS.heatColumns) w.push('The heatmap was larger than Tug shows; the extra rows or columns were left out.');
  rows = rows.slice(0, Math.min(LIMITS.heatRows, values.length)); columns = columns.slice(0, LIMITS.heatColumns);
  values = values.slice(0, rows.length).map(row => columns.map((_, i) => row[i] ?? null));
  return { kind: 'heatmap' as const, ...common, rows, columns, values };
}

function table(r: Rec, common: Common, w: string[]) {
  let cols = (arr(r.columns) ?? arr(r.headers) ?? arr(r.header) ?? []).map((c, i) => cleanText(isRec(c) ? first(c.name, c.label, c.title) : c) ?? `Column ${i + 1}`);
  let rowsRaw = arr(r.rows) ?? arr(r.data) ?? [];
  if (rowsRaw.length && rowsRaw.every(isRec)) { // rows of records
    if (!cols.length) cols = Object.keys(rowsRaw[0] as Rec).map(k => cleanText(k)!);
    const keys = Object.keys(rowsRaw[0] as Rec);
    rowsRaw = (rowsRaw as Rec[]).map(row => keys.map(k => row[k]));
  }
  if (!cols.length || !rowsRaw.length) fail('This table needs columns and rows.');
  if (cols.length > LIMITS.tableColumns) { w.push(`Showed the first ${LIMITS.tableColumns} of ${cols.length} columns.`); cols = cols.slice(0, LIMITS.tableColumns); }
  if (rowsRaw.length > LIMITS.tableRows) { w.push(`Showed the first ${LIMITS.tableRows} of ${rowsRaw.length} rows.`); rowsRaw = rowsRaw.slice(0, LIMITS.tableRows); }
  const rows: Cell[][] = rowsRaw.filter(Array.isArray).map(row => cols.map((_, i) => {
    const v = (row as unknown[])[i];
    if (v == null || v === '') return null;
    if (typeof v === 'number') return Number.isFinite(v) ? v : null;
    return cleanText(typeof v === 'boolean' ? (v ? 'Yes' : 'No') : v, 160) ?? null;
  }));
  // A column is numeric when every filled cell parses as a number: then it sorts by value and gets a data bar.
  const columns: Column[] = cols.map((name, i) => {
    const cells = rows.map(row => row[i]).filter(v => v != null);
    const numeric = i > 0 && cells.length > 0 && cells.every(v => parseNumber(v) !== null);
    return { name, numeric, unit: numeric ? impliedUnit(cells) : undefined };
  });
  return { kind: 'table' as const, ...common, columns, rows };
}

function kpi(r: Rec, common: Common, w: string[]) {
  let list = first(arr(r.metrics), arr(r.kpis), arr(r.stats), arr(r.data), arr(r.values)) ?? [];
  if (!list.length && isRec(r.data)) list = Object.entries(r.data).map(([label, value]) => ({ label, value }));
  const metrics: Metric[] = [];
  for (const m of list) {
    if (!isRec(m)) continue;
    const label = cleanText(first(m.label, m.name, m.title, m.metric));
    if (!label) continue;
    const rawValue = first(m.value, m.amount, m.count, m.number, m.current);
    const value = parseNumber(rawValue);
    // A change is a percent only when the model said so (a "%" or a percent key); otherwise it is
    // shown as written, in the metric's own unit when the change carried that unit ("$5" -> "+$5").
    const pctRaw = first(m.changePercent, m.changePct, m.percentChange, m.pct);
    const absRaw = first(m.change, m.delta, m.diff, m.difference, m.growth);
    const rawChange = pctRaw ?? absRaw;
    const change = parseNumber(rawChange);
    const isPct = pctRaw !== undefined || (typeof rawChange === 'string' && /%\s*\)?$/.test(rawChange.trim())) || String(m.changeUnit ?? '').trim() === '%';
    const changeUnit = isPct ? '%' : typeof rawChange === 'string' ? impliedUnit([rawChange]) : undefined;
    const trend = first(arr(m.trend), arr(m.sparkline), arr(m.history), arr(m.series));
    const good = String(m.goodWhen ?? m.better ?? '').toLowerCase();
    metrics.push({
      label, value,
      unit: cleanUnit(first(m.unit, m.units)) ?? (rawValue !== undefined ? impliedUnit([rawValue]) : undefined) ?? common.unit,
      ...(change != null ? { change, ...(changeUnit ? { changeUnit } : {}) } : {}),
      ...(cleanText(first(m.changeLabel, m.vs, m.period, m.compared), 40) ? { changeLabel: cleanText(first(m.changeLabel, m.vs, m.period, m.compared), 40) } : {}),
      ...(trend && trend.length >= 2 ? { trend: trend.slice(-LIMITS.trend).map(parseNumber) } : {}),
      ...(trend && trend.length > LIMITS.trend ? (w.push(`The trend for ${label} showed its last ${LIMITS.trend} of ${trend.length} points.`), {}) : {}),
      ...(good === 'down' || good === 'lower' ? { goodWhen: 'down' as const } : good === 'up' || good === 'higher' ? { goodWhen: 'up' as const } : {}),
    });
  }
  if (!metrics.length) fail('This needs metrics like [{"label":"Revenue","value":1200}].');
  if (metrics.length > LIMITS.metrics) { w.push(`Showed the first ${LIMITS.metrics} of ${metrics.length} numbers.`); metrics.length = LIMITS.metrics; }
  const missing = metrics.filter(m => m.value == null).length;
  if (missing) w.push(`${missing} number${missing === 1 ? ' is' : 's are'} missing and shown as "No data".`);
  return { kind: 'kpi' as const, ...common, metrics };
}

/** "2026-03-04", "2026-03", "2026", "Mar 2026", epoch ms. UTC throughout. */
export function parseDate(v: unknown): number | null {
  if (typeof v === 'number' && Number.isFinite(v)) return v > 1e11 && v < 1e14 ? v : Number.isInteger(v) && v >= 1000 && v <= 3000 ? Date.UTC(v, 0, 1) : null;
  if (typeof v !== 'string' || !v.trim()) return null;
  const t = v.trim().replace(/\s+/g, ' ');
  const ok = (y: number, mo: number, d = 1, h = 0, mi = 0) => {
    if (y < 1000 || y > 3000 || mo < 0 || mo > 11 || d < 1 || d > 31 || h > 23 || mi > 59) return null;
    const ms = Date.UTC(y, mo, d, h, mi);
    return new Date(ms).getUTCDate() === d ? ms : null; // "Feb 30" is not a date
  };
  let m = /^(\d{4})$/.exec(t); if (m) return ok(+m[1], 0);
  m = /^(\d{4})[-/](\d{1,2})$/.exec(t); if (m) return ok(+m[1], +m[2] - 1);
  m = /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})$/.exec(t); if (m) return ok(+m[1], +m[2] - 1, +m[3]);
  // ISO with a time: no zone means UTC (Tug shows UTC everywhere), an explicit zone is respected.
  m = /^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::\d{2}(?:\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?$/i.exec(t);
  if (m) {
    if (!m[6] || /^z$/i.test(m[6])) return ok(+m[1], +m[2] - 1, +m[3], +m[4], +m[5]);
    const n = Date.parse(t.replace(' ', 'T'));
    return Number.isFinite(n) ? n : null;
  }
  m = /^(?:q([1-4]) ?(\d{4})|(\d{4}) ?q([1-4]))$/i.exec(t); if (m) return ok(+(m[2] ?? m[3]), (+(m[1] ?? m[4]) - 1) * 3);
  const mon = (w: string) => MONTH_INDEX[w.toLowerCase().replace(/\.$/, '')];
  m = /^([A-Za-z]{3,9}\.?) (\d{4})$/.exec(t); if (m && mon(m[1]) != null) return ok(+m[2], mon(m[1])!);
  m = /^(\d{1,2}) ([A-Za-z]{3,9}\.?),? (\d{4})$/.exec(t); if (m && mon(m[2]) != null) return ok(+m[3], mon(m[2])!, +m[1]);
  m = /^([A-Za-z]{3,9}\.?) (\d{1,2})(?:st|nd|rd|th)?,? (\d{4})$/.exec(t); if (m && mon(m[1]) != null) return ok(+m[3], mon(m[1])!, +m[2]);
  // Anything else ("Phase 1", "Sprint 2", "next week") is not a date. Date.parse would invent one.
  return null;
}
/** Full month names and their usual abbreviations only: "Marketing 2026" is not March. */
const MONTH_INDEX: Record<string, number> = Object.fromEntries(['january', 'february', 'march', 'april', 'may', 'june', 'july', 'august', 'september', 'october', 'november', 'december']
  .flatMap((m, i) => [[m, i], [m.slice(0, 3), i], ...(m === 'september' ? [['sept', i]] : []), ...(m === 'june' || m === 'july' ? [[m, i]] : [])]));

function timeline(r: Rec, common: Common, w: string[]) {
  const list = first(arr(r.events), arr(r.milestones), arr(r.items), arr(r.tasks), arr(r.data)) ?? [];
  const events: TimelineEvent[] = [];
  let dropped = 0, swapped = 0, dateOnly = true;
  for (const e of list.slice(0, LIMITS.events)) {
    if (!isRec(e)) { dropped++; continue; }
    const label = cleanText(first(e.label, e.name, e.title, e.task, e.event));
    const startRaw = first(e.start, e.date, e.from, e.begin, e.when, e.at);
    let start = parseDate(startRaw), end = parseDate(first(e.end, e.to, e.until, e.finish));
    if (!label || start == null) { dropped++; continue; }
    if (typeof startRaw === 'string' && /\d{1,2}:\d{2}/.test(startRaw)) dateOnly = false;
    if (end != null && end < start) { [start, end] = [end, start]; swapped++; }
    events.push({ label, start, ...(end != null && end !== start ? { end } : {}), ...(cleanText(first(e.group, e.lane, e.owner, e.category)) ? { group: cleanText(first(e.group, e.lane, e.owner, e.category)) } : {}), ...(cleanText(first(e.detail, e.description, e.note), 140) ? { detail: cleanText(first(e.detail, e.description, e.note), 140) } : {}) });
  }
  if (list.length > LIMITS.events) w.push(`Showed the first ${LIMITS.events} of ${list.length} events.`);
  if (dropped) w.push(`${dropped} event${dropped === 1 ? ' had' : 's had'} no name or no readable date and ${dropped === 1 ? 'was' : 'were'} left out.`);
  if (swapped) w.push(`${swapped} event${swapped === 1 ? ' ended' : 's ended'} before ${swapped === 1 ? 'it' : 'they'} started; Tug swapped the dates.`);
  if (!events.length) fail('This timeline has no events with a name and a date.');
  events.sort((a, b) => a.start - b.start);
  return { kind: 'timeline' as const, ...common, events, dateOnly };
}

function flow(r: Rec, common: Common, w: string[]) {
  const rawNodes = arr(r.nodes) ?? arr(r.steps) ?? [];
  const nodes: FlowNode[] = [];
  const ids = new Map<string, string>();
  const byLabel = new Map<string, string>();
  const slug = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'n';
  const addNode = (id: string, label: string, detail?: string) => {
    if (ids.has(id.toLowerCase())) { w.push(`Two steps share the id "${cleanText(id, 24)}"; the second was left out.`); return ids.get(id.toLowerCase())!; }
    if (nodes.length >= LIMITS.nodes) return undefined;
    nodes.push({ id, label, ...(detail ? { detail } : {}) });
    ids.set(id.toLowerCase(), id);
    if (!byLabel.has(label.toLowerCase())) byLabel.set(label.toLowerCase(), id);
    return id;
  };
  for (const n of rawNodes) {
    if (typeof n === 'string' || typeof n === 'number') { const label = cleanText(n, 60)!; addNode(slug(label), label); continue; }
    if (!isRec(n)) continue;
    const label = cleanText(first(n.label, n.name, n.title, n.text, n.id), 60);
    if (!label) continue;
    addNode(String(cleanText(first(n.id, n.key), 40) ?? slug(label)), label, cleanText(first(n.detail, n.description, n.note), 90));
  }
  if (rawNodes.length > LIMITS.nodes) w.push(`Showed the first ${LIMITS.nodes} of ${rawNodes.length} steps.`);
  const edges: FlowEdge[] = [];
  let dropped = 0;
  const rawEdges = first(arr(r.edges), arr(r.links), arr(r.connections), arr(r.arrows)) ?? [];
  for (const e of rawEdges.slice(0, LIMITS.edges)) {
    const from = Array.isArray(e) ? cleanText(e[0], 60) : isRec(e) ? cleanText(first(e.from, e.source, e.start, e.a), 60) : undefined;
    const to = Array.isArray(e) ? cleanText(e[1], 60) : isRec(e) ? cleanText(first(e.to, e.target, e.end, e.b), 60) : undefined;
    if (!from || !to) { dropped++; continue; }
    const find = (k: string) => ids.get(k.toLowerCase()) ?? byLabel.get(k.toLowerCase());
    const fromId = find(from) ?? (rawNodes.length ? undefined : addNode(slug(from), from));
    const toId = find(to) ?? (rawNodes.length ? undefined : addNode(slug(to), to));
    if (!fromId || !toId || fromId === toId) { dropped++; continue; }
    if (edges.some(x => x.from === fromId && x.to === toId)) continue;
    const label = Array.isArray(e) ? cleanText(e[2], 30) : isRec(e) ? cleanText(first(e.label, e.text, e.when), 30) : undefined;
    edges.push({ from: fromId, to: toId, ...(label ? { label } : {}) });
  }
  if (dropped) w.push(`${dropped} arrow${dropped === 1 ? ' pointed' : 's pointed'} at a step that is not in the list and ${dropped === 1 ? 'was' : 'were'} left out.`);
  if (!nodes.length) fail('This flow has no steps.');
  // Steps with no arrows at all: a plain sequence, in the order given.
  if (!edges.length && !rawEdges.length && nodes.length > 1) {
    for (let i = 1; i < nodes.length; i++) edges.push({ from: nodes[i - 1].id, to: nodes[i].id });
    w.push('No arrows were given, so the steps are shown in the order written.');
  }
  const dir = String(first(r.direction, r.orientation, r.layout) ?? '').toUpperCase();
  return { kind: 'flow' as const, ...common, nodes, edges, direction: (/^(TB|TD|VERTICAL|DOWN)$/.test(dir) ? 'TB' : 'LR') as 'LR' | 'TB' };
}

function map(r: Rec, common: Common, w: string[]) {
  const region = String(r.region ?? r.area ?? r.geography ?? 'us').toLowerCase();
  if (!/^(us|usa|us-states|united states|states|america)$/.test(region)) fail(`Map lite draws US states only. "${cleanText(region, 30)}" can be shown as a bar chart instead.`);
  const entries: [string, unknown][] = [];
  const d = first<unknown>(r.data, r.states, r.values, r.regions);
  if (isRec(d)) entries.push(...Object.entries(d));
  else if (Array.isArray(d)) for (const e of d) if (isRec(e)) entries.push([String(first(e.state, e.code, e.name, e.label, e.id) ?? ''), first(e.value, e.count, e.amount, e.v)]);
  const seen = new Map<string, MapValue>();
  const unknown: string[] = [];
  for (const [k, v] of entries) {
    const st = usState(k);
    if (!st) { if (k) unknown.push(k); continue; }
    if (seen.has(st.code)) { w.push(`${st.name} was given twice; Tug kept the first value.`); continue; }
    seen.set(st.code, { code: st.code, name: st.name, value: parseNumber(v) });
  }
  if (unknown.length) w.push(`Not US states, left out: ${unknown.slice(0, 4).map(u => cleanText(u, 24)).join(', ')}${unknown.length > 4 ? ` and ${unknown.length - 4} more` : ''}.`);
  const values = [...seen.values()];
  if (!values.some(v => v.value != null)) fail('This map has no state values.');
  return { kind: 'map' as const, ...common, unit: common.unit ?? impliedUnit(entries.map(e => e[1])), region: 'us-states' as const, values };
}

/** Every number the spec draws. The repair guard checks these against the model's original text. */
export function specNumbers(spec: VisualSpec): number[] {
  switch (spec.kind) {
    case 'bar': case 'line': case 'area': return spec.series.flatMap(s => s.values).filter((v): v is number => v != null);
    case 'pie': case 'donut': return spec.values.filter((v): v is number => v != null);
    case 'scatter': return spec.points.flatMap(p => [p.x, p.y, ...(p.size != null ? [p.size] : [])]);
    case 'heatmap': return spec.values.flat().filter((v): v is number => v != null);
    case 'table': return spec.rows.flat().map(parseNumber).filter((v): v is number => v != null);
    case 'kpi': return spec.metrics.flatMap(m => [m.value, m.change ?? null, ...(m.trend ?? [])]).filter((v): v is number => v != null);
    case 'map': return spec.values.map(v => v.value).filter((v): v is number => v != null);
    case 'timeline': case 'flow': return [];
  }
}

/**
 * A ```json block that is plainly a chart spec. Small models fence charts as json (a 4B model did so
 * for every chart in the 28 Nov gallery, often with no title). To keep a JSON payload the person asked
 * for as code: the type must be a canonical chart name (never "table" or aliases like "process" or
 * "stats"), that kind's own data keys must be present, and it must normalize cleanly. The card then
 * says it was drawn from a JSON block, with the code one click away.
 */
const JSON_FENCE_KEYS: Record<string, string[][]> = {
  bar: [['series', 'datasets', 'data', 'values']], line: [['series', 'datasets', 'data', 'values']], area: [['series', 'datasets', 'data', 'values']],
  pie: [['series', 'data', 'values']], donut: [['series', 'data', 'values']], scatter: [['series', 'points', 'data']],
  heatmap: [['values', 'cells', 'series']], kpi: [['metrics']], timeline: [['events']], flow: [['nodes'], ['edges', 'links']], map: [['data', 'states']],
};
export function isChartJson(source: string): boolean {
  if (source.length > LIMITS.source) return false;
  const parsed = parseLooseJson(source);
  if (!isRec(parsed.value)) return false;
  const v = parsed.value;
  const t = String(v.type ?? v.kind ?? '').trim().toLowerCase();
  const need = JSON_FENCE_KEYS[t];
  if (!need || !need.every(group => group.some(k => v[k] != null))) return false;
  return normalizeVisual(v).ok;
}
