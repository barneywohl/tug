/** Model output is bounded data. Unknown fields are rejected, never interpreted. */
export const WIDGET_BYTES = 32_000;
/** Cheap candidate detection. The linear reply parser and strict validator decide rendering.
 * Ordinary JSON stays code; routing it here also preserves block identity on restore. */
export function hasWidgetFence(text: string): boolean {
  return /(?:^|\n)[ \t]{0,3}(?:`{3,}|~{3,})[ \t]*(?:tug-widget|json)(?:[ \t]|\r?\n|$)/i.test(text.slice(0, 200_000));
}

export type WidgetSpec = { title: string } & (
  | { type: 'flashcards'; cards: { front: string; hint?: string; back: string }[] }
  | { type: 'quiz'; questions: { prompt: string; options: string[]; answer: number; explanation?: string }[] }
  | { type: 'checklist'; items: { text: string; checked?: boolean }[] }
  | { type: 'comparison'; columns: string[]; rows: string[][] }
  | { type: 'steps'; steps: { title: string; body: string }[] }
  | { type: 'chart'; bars: { label: string; value: number }[]; unit?: string }
);

type Obj = Record<string, unknown>;
const object = (x: unknown): x is Obj => !!x && typeof x === 'object' && !Array.isArray(x);
const keys = (x: Obj, allowed: string[]) => Object.keys(x).every(k => allowed.includes(k));
const text = (x: unknown, max = 600): x is string => typeof x === 'string' && !!x.trim() && x.length <= max && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/.test(x);
const optionalText = (x: unknown, max = 600) => x === undefined || text(x, max);
const list = (x: unknown, max = 40): x is unknown[] => Array.isArray(x) && x.length > 0 && x.length <= max;

export function parseWidget(source: string): WidgetSpec | null {
  if (source.length > WIDGET_BYTES || new TextEncoder().encode(source).length > WIDGET_BYTES) return null;
  try {
    const s: unknown = JSON.parse(source);
    if (!object(s) || !text(s.title, 120)) return null;
    switch (s.type) {
      case 'flashcards':
        if (!keys(s, ['type', 'title', 'cards']) || !list(s.cards) || !s.cards.every(c => object(c) && keys(c, ['front', 'hint', 'back']) && text(c.front, 200) && optionalText(c.hint, 200) && text(c.back))) return null;
        break;
      case 'quiz':
        if (!keys(s, ['type', 'title', 'questions']) || !list(s.questions, 20) || !s.questions.every(q => object(q) && keys(q, ['prompt', 'options', 'answer', 'explanation']) && text(q.prompt) && list(q.options, 6) && q.options.length >= 2 && q.options.every(o => text(o, 300)) && Number.isInteger(q.answer) && Number(q.answer) >= 0 && Number(q.answer) < q.options.length && optionalText(q.explanation))) return null;
        break;
      case 'checklist':
        if (!keys(s, ['type', 'title', 'items']) || !list(s.items) || !s.items.every(i => object(i) && keys(i, ['text', 'checked']) && text(i.text) && (i.checked === undefined || typeof i.checked === 'boolean'))) return null;
        break;
      case 'comparison':
        if (!keys(s, ['type', 'title', 'columns', 'rows']) || !list(s.columns, 8) || !s.columns.every(c => text(c, 120)) || !list(s.rows) || !s.rows.every(r => Array.isArray(r) && r.length === (s.columns as unknown[]).length && r.every(c => text(c)))) return null;
        break;
      case 'steps':
        if (!keys(s, ['type', 'title', 'steps']) || !list(s.steps) || !s.steps.every(i => object(i) && keys(i, ['title', 'body']) && text(i.title, 200) && text(i.body, 1200))) return null;
        break;
      case 'chart':
        if (!keys(s, ['type', 'title', 'bars', 'unit']) || !optionalText(s.unit, 30) || !list(s.bars) || !s.bars.every(b => object(b) && keys(b, ['label', 'value']) && text(b.label, 120) && typeof b.value === 'number' && Number.isFinite(b.value) && Math.abs(b.value) <= 1e12)) return null;
        break;
      default: return null;
    }
    return s as WidgetSpec;
  } catch { return null; }
}

export type WidgetState = { revealed?: boolean[]; answers?: number[]; checked?: boolean[]; step?: number; sort?: number; descending?: boolean };
/** Never trust history data either. Keep only the fields used by this spec. */
export function cleanWidgetState(s: WidgetSpec, value: unknown): WidgetState {
  const v = object(value) ? value : {};
  const booleans = (x: unknown, n: number) => Array.from({ length: n }, (_, i) => Array.isArray(x) && x[i] === true);
  switch (s.type) {
    case 'flashcards': return { revealed: booleans(v.revealed, s.cards.length) };
    case 'quiz': return { answers: s.questions.map((q, i) => Array.isArray(v.answers) && Number.isInteger(v.answers[i]) && v.answers[i] >= 0 && v.answers[i] < q.options.length ? v.answers[i] : -1) };
    case 'checklist': return { checked: s.items.map((item, i) => Array.isArray(v.checked) && typeof v.checked[i] === 'boolean' ? v.checked[i] : !!item.checked) };
    case 'steps': return { step: Number.isInteger(v.step) ? Math.max(0, Math.min(Number(v.step), s.steps.length - 1)) : 0 };
    case 'comparison': return { sort: Number.isInteger(v.sort) && Number(v.sort) >= 0 && Number(v.sort) < s.columns.length ? Number(v.sort) : -1, descending: v.descending === true };
    case 'chart': return {};
  }
}

/** Source is also stored and checked, so a hash collision cannot reuse another widget's state. */
export function widgetKey(source: string, index: number): string {
  let hash = 2166136261;
  for (let i = 0; i < source.length; i++) hash = Math.imul(hash ^ source.charCodeAt(i), 16777619);
  return `${index}:${(hash >>> 0).toString(36)}`;
}
