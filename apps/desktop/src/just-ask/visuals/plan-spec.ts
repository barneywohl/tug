/**
 * ```steps and ```compare blocks: the plan and Compare visuals.
 * Both accept small JSON or a plain-text form, so a model that skips the JSON
 * still gets a good picture.
 */
import { LIMITS, tableCells } from './segments';

export type StepStatus = 'done' | 'now' | 'next' | 'blocked';
export type Step = { title: string; detail?: string; status: StepStatus; meta?: string };
export type StepsSpec = { title?: string; steps: Step[] };

export type CompareSpec = {
  title?: string;
  options: string[];
  rows: { label: string; values: string[]; better?: 'low' | 'high' }[];
  pick?: number;
  why?: string;
};

export class PlanSpecError extends Error {}

const MAX_ITEMS = 24;
const isRecord = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v);
const str = (v: unknown, max = 240): string | undefined => {
  if (typeof v === 'number' && Number.isFinite(v)) return String(v);
  if (typeof v === 'boolean') return v ? 'Yes' : 'No';
  if (typeof v !== 'string') return undefined;
  const t = v.replace(/[\u0000-\u001f]/g, ' ').trim();
  return t ? t.slice(0, max) : undefined;
};
const tryJson = (s: string): unknown => { try { return JSON.parse(s); } catch { return undefined; } };

function status(v: unknown, fallback: StepStatus): StepStatus {
  const s = String(v ?? '').toLowerCase();
  if (/^(done|complete|completed|finished|ok|x)$/.test(s)) return 'done';
  if (/^(now|doing|current|active|running|in[ _-]?progress|working)$/.test(s)) return 'now';
  if (/^(blocked|stuck|failed|waiting)$/.test(s)) return 'blocked';
  return fallback;
}

export function parseSteps(source: string): StepsSpec {
  if (source.length > LIMITS.steps) throw new PlanSpecError('This plan is too long to draw.');
  const json = tryJson(source);
  const spec: StepsSpec = { steps: [] };
  if (json !== undefined) {
    const list = Array.isArray(json) ? json : isRecord(json) ? json.steps : undefined;
    if (isRecord(json)) spec.title = str(json.title, 120);
    if (!Array.isArray(list)) throw new PlanSpecError('A plan needs a list of steps.');
    for (const item of list.slice(0, MAX_ITEMS)) {
      if (typeof item === 'string') { const t = str(item); if (t) spec.steps.push({ title: t, status: 'next' }); continue; }
      if (!isRecord(item)) continue;
      const title = str(item.title ?? item.name ?? item.step ?? item.label, 160);
      if (!title) continue;
      spec.steps.push({ title, detail: str(item.detail ?? item.description ?? item.note), status: status(item.status ?? (item.done === true ? 'done' : undefined), 'next'), meta: str(item.time ?? item.when ?? item.owner ?? item.meta, 40) });
    }
  } else {
    for (const raw of source.split('\n')) {
      const line = raw.trim();
      if (!line) continue;
      if (!spec.title && /^#{1,6}\s+/.test(line)) { spec.title = line.replace(/^#+\s+/, '').slice(0, 120); continue; }
      const m = /^(?:[-*+]|\d+[.)])?\s*(?:\[( |x|X|~|!)\]\s*)?(.+)$/.exec(line);
      if (!m) continue;
      const mark = m[1];
      const [title, ...rest] = m[2].split(/:\s+/);
      spec.steps.push({ title: title.slice(0, 160), detail: rest.join(': ') || undefined, status: mark === 'x' || mark === 'X' ? 'done' : mark === '~' ? 'now' : mark === '!' ? 'blocked' : 'next' });
      if (spec.steps.length >= MAX_ITEMS) break;
    }
  }
  if (!spec.steps.length) throw new PlanSpecError('This plan has no steps.');
  return spec;
}

export function parseCompare(source: string): CompareSpec {
  if (source.length > LIMITS.compare) throw new PlanSpecError('This comparison is too large to draw.');
  const json = tryJson(source);
  let spec: CompareSpec;
  if (json !== undefined) {
    if (!isRecord(json)) throw new PlanSpecError('A comparison needs a JSON object.');
    const options = (Array.isArray(json.options) ? json.options : []).slice(0, 6).map(o => isRecord(o) ? str(o.name ?? o.label, 60) : str(o, 60)).filter((o): o is string => !!o);
    const rows = (Array.isArray(json.rows) ? json.rows : []).slice(0, MAX_ITEMS).flatMap(r => {
      if (!isRecord(r)) return [];
      const label = str(r.label ?? r.name, 80);
      if (!label) return [];
      const values = Array.isArray(r.values) ? r.values.slice(0, options.length).map(v => str(v, 160) ?? '') : [];
      const better: 'low' | 'high' | undefined = r.better === 'low' || r.better === 'high' ? r.better : undefined;
      return [{ label, values, better }];
    });
    const pickName = str(json.pick ?? json.winner ?? json.recommended, 60);
    const pickIndex = typeof json.pick === 'number' ? (Number.isInteger(json.pick) ? json.pick : -1) : pickName ? options.findIndex(o => o.toLowerCase() === pickName.toLowerCase()) : -1;
    spec = { title: str(json.title, 120), options, rows, pick: pickIndex >= 0 && pickIndex < options.length ? pickIndex : undefined, why: str(json.why ?? json.reason, 300) };
  } else {
    const lines = source.split('\n').filter(l => /^\s*\|.*\|\s*$/.test(l) && !/^\s*\|[\s:|-]*-[\s:|-]*\|\s*$/.test(l));
    if (lines.length < 2) throw new PlanSpecError('A comparison needs JSON or a table.');
    const head = tableCells(lines[0]);
    spec = { options: head.slice(1, 7), rows: lines.slice(1, MAX_ITEMS + 1).map(l => { const c = tableCells(l); return { label: c[0], values: c.slice(1, head.length) }; }) };
    const pickLine = /^\s*pick\s*:\s*(.+)$/im.exec(source);
    if (pickLine) { const i = spec.options.findIndex(o => o.toLowerCase() === pickLine[1].trim().toLowerCase()); if (i >= 0) spec.pick = i; }
  }
  if (spec.options.length < 2) throw new PlanSpecError('A comparison needs at least two options.');
  if (!spec.rows.length) throw new PlanSpecError('A comparison needs at least one row.');
  spec.rows = spec.rows.map(r => ({ ...r, values: Array.from({ length: spec.options.length }, (_, i) => r.values[i] ?? '') }));
  return spec;
}

/** For rows marked better low or high, which column wins, if the values are numbers. */
export function bestIndex(values: string[], better?: 'low' | 'high'): number {
  if (!better) return -1;
  const nums = values.map(v => { const m = /-?\d[\d,]*(?:\.\d+)?/.exec(v); return m ? Number(m[0].replace(/,/g, '')) : NaN; });
  if (nums.filter(Number.isFinite).length < 2) return -1;
  let best = -1;
  nums.forEach((n, i) => { if (!Number.isFinite(n)) return; if (best < 0 || (better === 'low' ? n < nums[best] : n > nums[best])) best = i; });
  return best;
}
