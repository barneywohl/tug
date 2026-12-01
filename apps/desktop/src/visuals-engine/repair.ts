/**
 * The repair path, in order:
 *  1. normalizeVisual repairs what it safely can (JSON slips, aliases, shapes) and lists each repair.
 *  2. Still not drawable and the host can ask the model: one retry with the exact reasons (repairPrompt).
 *  3. The retry is accepted only if every number it draws already appeared in the original block.
 *     A repair that adds a number is refused: Tug never draws data the model made up while fixing.
 *  4. Otherwise the card shows the reason and the source, never a wrong picture.
 */
import { normalizeVisual, parseDate, parseLooseJson, parseNumber, specNumbers } from './normalize';
import { repairPrompt } from './prompt';
import type { NormalizeResult, VisualSpec } from './spec';

/** Keys whose values are words (titles, names, labels), not data. */
const TEXT_WORDS = 'type|kind|chart|title|heading|subtitle|caption|description|summary|takeaway|source|sourcenote|sources|from|name|label|labels|categories|category|xlabel|ylabel|unit|units|id|key|group|lane|owner|detail|note|changelabel|vs|period|region|direction|layout|orientation|columns|headers|header|rows';
const TEXT_KEYS = /^(type|kind|chart|title|heading|subtitle|caption|description|summary|takeaway|source|sourcenote|sources|from|name|label|labels|categories|category|xlabel|ylabel|unit|units|id|key|group|lane|owner|detail|note|changelabel|vs|period|region|direction|layout|orientation|columns|headers|header|rows)$/i;

/** Every number written in a text, read the way parseNumber reads it (no bare mantissa from "1.5k"). */
export function numbersIn(text: string): number[] {
  const out: number[] = [];
  for (const m of text.matchAll(/\(?-?[$€£¥₹]?(?:\d{1,3}(?:,\d{3})+(?!\d)|\d+)(?:\.\d+)?(?:e[+-]?\d+)?(?:K|k|M|B|bn|T)?%?\)?/g)) {
    const n = parseNumber(m[0]);
    if (n != null) out.push(n);
  }
  return out;
}

type Evidence = { values: number[]; text: Set<number>; dates: Set<number> };

/**
 * What the original block actually said. values: numbers in data positions (not titles, names
 * or labels), as a multiset. text: every number anywhere in it (for titles and notes). dates:
 * every date it wrote.
 */
function evidence(original: string): Evidence {
  const values: number[] = [];
  const dates = new Set<number>();
  const parsed = parseLooseJson(original).value;
  const walk = (v: unknown, key: string, depth: number) => {
    if (depth > 12) return;
    if (Array.isArray(v)) { for (const x of v) walk(x, key, depth + 1); return; }
    if (v && typeof v === 'object') { for (const [k, x] of Object.entries(v)) walk(x, TEXT_KEYS.test(k) && !(k === 'rows' && Array.isArray(x) && x.every(Array.isArray)) ? k : '', depth + 1); return; }
    if (typeof v === 'string') { const d = parseDate(v); if (d != null) { dates.add(d); return; } }
    if (key) return;
    if (typeof v === 'number') { if (Number.isFinite(v)) values.push(v); return; }
    if (typeof v === 'string') { const n = parseNumber(v); if (n != null) values.push(n); else values.push(...numbersIn(v)); }
  };
  if (parsed !== undefined) walk(parsed, '', 0);
  else {
    // Not JSON even after repair: blank out the words (titles, names, labels) before reading numbers,
    // so "Q3 2024" in a title cannot become data. A list of 3-digit numbers ("100,200,300") is read
    // both as a list and as one grouped number, since broken JSON cannot say which it meant.
    const masked = maskTextValues(original);
    values.push(...numbersIn(masked), ...numbersIn(masked.replace(/,(?=\d)/g, ', ')).filter(n => !numbersIn(masked).includes(n)));
  }
  return { values, text: new Set(numbersIn(original)), dates };
}

/** Blank the value after every text key ("title": "...", "labels": [...]), scanning brackets by depth. */
function maskTextValues(text: string): string {
  const key = new RegExp(`(["']?)(${TEXT_WORDS})\\1\\s*:\\s*`, 'gi');
  let out = '', last = 0, m: RegExpExecArray | null;
  while ((m = key.exec(text))) {
    let i = m.index + m[0].length;
    const open = text[i];
    if (open === '"' || open === "'") { i++; while (i < text.length && text[i] !== open) { if (text[i] === '\\') i++; i++; } i++; }
    else if (open === '[' || open === '{') { let depth = 0; let q: string | null = null; for (; i < text.length; i++) { const c = text[i]; if (q) { if (c === '\\') i++; else if (c === q) q = null; continue; } if (c === '"' || c === "'") q = c; else if (c === '[' || c === '{') depth++; else if (c === ']' || c === '}') { depth--; if (depth === 0) { i++; break; } } } }
    else continue;
    out += text.slice(last, m.index + m[0].length) + '""';
    last = i; key.lastIndex = i;
  }
  return out + text.slice(last);
}

const near = (a: number, b: number) => a === b || Math.abs(a - b) <= Math.max(1e-9, Math.abs(b) * 1e-9);

/** Words in the repaired spec that may carry numbers: they must appear somewhere in the original. */
function textFields(spec: VisualSpec): string[] {
  const out = [spec.title, spec.subtitle, spec.source];
  if (spec.kind === 'kpi') out.push(...spec.metrics.map(m => m.changeLabel));
  if (spec.kind === 'timeline') out.push(...spec.events.map(e => e.detail));
  if (spec.kind === 'flow') out.push(...spec.nodes.map(n => n.detail));
  return out.filter((t): t is string => !!t);
}

/**
 * Numbers and dates the repaired spec draws that the original block did not contain.
 * Each original value can be used once (a multiset), signs must match, and table text cells,
 * titles, notes and timeline dates are checked too.
 */
export function inventedNumbers(spec: VisualSpec, original: string): number[] {
  const ev = evidence(original);
  const pool = [...ev.values];
  const invented: number[] = [];
  const take = (v: number) => { const i = pool.findIndex(k => near(k, v)); if (i < 0) invented.push(v); else pool.splice(i, 1); };
  for (const v of specNumbers(spec)) take(v);
  if (spec.kind === 'table') for (const row of spec.rows) for (const c of row) if (typeof c === 'string' && parseNumber(c) == null) for (const n of numbersIn(c)) take(n);
  for (const t of textFields(spec)) for (const n of numbersIn(t)) if (![...ev.text].some(k => near(k, n))) invented.push(n);
  if (spec.kind === 'timeline') for (const e of spec.events) for (const d of [e.start, e.end]) if (d != null && !ev.dates.has(d)) invented.push(d);
  return invented;
}

/** Units the repaired spec uses that the original never wrote (a fix must not turn dollars into percent). */
export function inventedUnits(spec: VisualSpec, original: string): string[] {
  const low = original.toLowerCase();
  const said = (u: string) => {
    if (u === '%') return /%|percent|pct/i.test(original);
    if (/^[$€£¥₹]$/.test(u)) return original.includes(u) || ({ '$': /usd|dollar/, '€': /eur/, '£': /gbp/, '¥': /jpy|yen/, '₹': /inr/ } as Record<string, RegExp>)[u].test(low);
    return new RegExp(`(^|[^a-z])${u.toLowerCase().replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}([^a-z]|$)`).test(low);
  };
  const units: string[] = [];
  const push = (u?: string) => { if (u) units.push(u); };
  push((spec as { unit?: string }).unit);
  if (spec.kind === 'scatter') push(spec.xUnit);
  if (spec.kind === 'table') spec.columns.forEach(c => push(c.unit));
  if (spec.kind === 'kpi') spec.metrics.forEach(m => { push(m.unit); push(m.changeUnit); });
  return [...new Set(units)].filter(u => !said(u));
}

/** Defaults the normalizer itself writes; never counted as words the model added. */
const DEFAULT_NAME = /^(value|series \d+|\d+|other \(\d+\))$/i;

/**
 * Words that give the numbers their meaning (labels, series and column names, steps, events) must
 * already be in the original, and a label written next to a value ("Jan 12") must keep that value.
 * Returns plain reasons; any reason refuses the fix.
 */
export function inventedWords(spec: VisualSpec, original: string): string[] {
  const low = original.toLowerCase();
  const has = (w: string) => DEFAULT_NAME.test(w.trim()) || low.includes(w.toLowerCase()) || (!!spec.title && w === spec.title && low.includes(spec.title.toLowerCase()));
  const words: string[] = [];
  const pairs: [string, number | null][] = [];
  switch (spec.kind) {
    case 'bar': case 'line': case 'area':
      words.push(...spec.labels, ...spec.series.map(x => x.name));
      if (spec.series.length === 1) spec.labels.forEach((l, i) => pairs.push([l, spec.series[0].values[i]]));
      break;
    case 'pie': case 'donut': words.push(...spec.labels); spec.labels.forEach((l, i) => pairs.push([l, spec.values[i]])); break;
    case 'scatter': words.push(...new Set(spec.points.map(p => p.series)), ...spec.points.map(p => p.label).filter((l): l is string => !!l)); break;
    case 'heatmap': words.push(...spec.rows, ...spec.columns); break;
    case 'table': words.push(...spec.columns.map(c => c.name), ...spec.rows.map(r => r[0]).filter((v): v is string => typeof v === 'string')); break;
    case 'kpi': words.push(...spec.metrics.map(m => m.label)); spec.metrics.forEach(m => pairs.push([m.label, m.value])); break;
    case 'timeline': words.push(...spec.events.map(e => e.label)); break;
    case 'flow': words.push(...spec.nodes.map(n => n.label)); break;
    case 'map': spec.values.forEach(v => { if (!low.includes(v.code.toLowerCase()) && !low.includes(v.name.toLowerCase())) words.push(v.name); else pairs.push([v.code, v.value], [v.name, v.value]); }); break;
  }
  const reasons = [...new Set(words.filter(w => !has(w)))].slice(0, 4).map(w => `"${w}" is not in the original`);
  // "Jan 12", "Jan: 12", "\"Jan\": 12": the number written right after a label must stay with it.
  for (const [label, v] of pairs) {
    if (v == null || label.length < 2) continue;
    const esc = label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const m = new RegExp(`(?:^|[^a-z0-9])${esc}["']?\\s*[:=]?\\s*\\(?(-?[$€£¥₹]?\\d[\\d,]*(?:\\.\\d+)?(?:K|k|M|B|bn)?%?)`, 'i').exec(original);
    const written = m ? parseNumber(m[1]) : null;
    if (written != null && !near(written, v)) reasons.push(`"${label}" was written with ${written}, not ${v}`);
  }
  return reasons;
}

/** Provenance the fix added that the original never claimed: dropped with a warning, never shown. */
function stripAddedClaims(spec: VisualSpec, original: string, warnings: string[]): VisualSpec {
  const out = { ...spec } as VisualSpec;
  if (out.source && !original.toLowerCase().includes(out.source.toLowerCase())) { warnings.push(`The fix added a source ("${out.source}") the original never named; Tug left it out.`); delete out.source; }
  if (out.estimate && !/estimat/i.test(original)) { warnings.push('The fix marked the numbers as an estimate, which the original did not; Tug left that out.'); delete out.estimate; }
  return out;
}

/** Pull the chart JSON out of a model reply: a ```chart fence, any fence, or the bare object. */
export function extractChartBlock(reply: string): string | null {
  const fence = /```(?:chart|json|viz|visual)?[^\n]*\n([\s\S]*?)(?:```|$)/i.exec(reply);
  const body = (fence ? fence[1] : reply).trim();
  if (/^none\.?$/i.test(body) || !/[{[]/.test(body)) return null;
  return body;
}

export type RepairOutcome =
  | { ok: true; spec: VisualSpec; warnings: string[]; repairedBy: 'rules' | 'model'; source: string }
  | { ok: false; errors: string[]; refused?: number[] };

/** One shot. `ask` sends a prompt to the same model and resolves with its full reply. */
export async function repairVisual(source: string, ask?: (prompt: string) => Promise<string>, first?: NormalizeResult): Promise<RepairOutcome> {
  const r = first ?? normalizeVisual(source);
  if (r.ok) return { ok: true, spec: r.spec, warnings: r.warnings, repairedBy: 'rules', source };
  if (!ask) return { ok: false, errors: r.errors };
  let reply: string;
  try { reply = await ask(repairPrompt(source, r.errors)); } catch { return { ok: false, errors: [...r.errors, 'Tug could not ask the model to fix it.'] }; }
  const block = extractChartBlock(reply);
  if (!block) return { ok: false, errors: [...r.errors, 'The model could not fix it without making numbers up.'] };
  const again = normalizeVisual(block);
  if (!again.ok) return { ok: false, errors: [...r.errors, ...again.errors.map(e => `After one fix: ${e}`)] };
  const invented = inventedNumbers(again.spec, source);
  if (invented.length) return { ok: false, errors: [...r.errors, 'The fix added numbers that were not in the original, so Tug did not draw it.'], refused: invented };
  const units = inventedUnits(again.spec, source);
  if (units.length) return { ok: false, errors: [...r.errors, `The fix changed the unit to ${units.join(', ')}, which the original never said, so Tug did not draw it.`] };
  const words = inventedWords(again.spec, source);
  if (words.length) return { ok: false, errors: [...r.errors, `The fix changed what the numbers mean (${words.join('; ')}), so Tug did not draw it.`] };
  const warnings = ['The model fixed this chart once; every number, unit and label is from its first answer.', ...again.warnings];
  return { ok: true, spec: stripAddedClaims(again.spec, source, warnings), warnings, repairedBy: 'model', source: block };
}
