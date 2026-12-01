/**
 * The same data as words and as a table: for screen readers (always present,
 * never hover-only), the "View data" toggle and Copy CSV.
 */
import { formatChange, formatDate, formatValue } from './format';
import { KIND_NAMES, type Cell, type VisualSpec } from './spec';

export type DataTable = { columns: string[]; rows: Cell[][] };

export function dataTable(spec: VisualSpec): DataTable {
  switch (spec.kind) {
    case 'bar': case 'line': case 'area': return { columns: [spec.xLabel ?? 'Label', ...spec.series.map(s => s.name)], rows: spec.labels.map((l, i) => [l, ...spec.series.map(s => s.values[i])]) };
    case 'pie': case 'donut': {
      const total = spec.values.reduce<number>((a, v) => a + (v ?? 0), 0);
      return { columns: ['Label', 'Value', 'Share'], rows: spec.labels.map((l, i) => [l, spec.values[i], spec.values[i] != null && total ? `${((spec.values[i]! / total) * 100).toFixed(1)}%` : null]) };
    }
    case 'scatter': return { columns: ['Label', 'Group', spec.xLabel ?? 'x', spec.yLabel ?? 'y', ...(spec.points.some(p => p.size != null) ? ['Size'] : [])], rows: spec.points.map(p => [p.label ?? '', p.series, p.x, p.y, ...(spec.points.some(q => q.size != null) ? [p.size ?? null] : [])]) };
    case 'heatmap': return { columns: ['', ...spec.columns], rows: spec.rows.map((r, i) => [r, ...spec.values[i]]) };
    case 'table': return { columns: spec.columns.map(c => c.name), rows: spec.rows };
    case 'kpi': return { columns: ['Label', 'Value', 'Unit', 'Change'], rows: spec.metrics.map(m => [m.label, m.value, m.unit ?? '', m.change != null ? formatChange(m.change, m.changeUnit) : null]) };
    case 'timeline': return { columns: ['Event', 'Start', 'End', 'Group'], rows: spec.events.map(e => [e.label, formatDate(e.start, !spec.dateOnly), e.end ? formatDate(e.end, !spec.dateOnly) : '', e.group ?? '']) };
    case 'flow': {
      const name = new Map(spec.nodes.map(n => [n.id, n.label]));
      return { columns: ['From', 'To', 'Label'], rows: spec.edges.map(e => [name.get(e.from) ?? e.from, name.get(e.to) ?? e.to, e.label ?? '']) };
    }
    case 'map': return { columns: ['State', 'Value'], rows: spec.values.map(v => [v.name, v.value]) };
  }
}

const csvCell = (v: Cell) => { const s = v == null ? '' : String(v); return /[",\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s; };
export const toCsv = (t: DataTable) => [t.columns, ...t.rows].map(r => r.map(csvCell).join(',')).join('\n');

/** One paragraph: what it is, the range, the extremes. Not hover-only (T3 Code issue #37230). */
export function describe(spec: VisualSpec): string {
  const name = KIND_NAMES[spec.kind];
  const head = `${name}${spec.title ? `: ${spec.title}` : ''}.`;
  const u = spec.unit;
  switch (spec.kind) {
    case 'bar': case 'line': case 'area': {
      const parts = spec.series.map(s => {
        const vals = s.values.map((v, i) => [v, i] as const).filter(([v]) => v != null) as [number, number][];
        if (!vals.length) return `${s.name}: no data.`;
        const max = vals.reduce((a, b) => b[0] > a[0] ? b : a), min = vals.reduce((a, b) => b[0] < a[0] ? b : a);
        return `${s.name}: highest ${formatValue(max[0], u)} at ${spec.labels[max[1]]}, lowest ${formatValue(min[0], u)} at ${spec.labels[min[1]]}.`;
      });
      return `${head} ${spec.labels.length} points from ${spec.labels[0]} to ${spec.labels[spec.labels.length - 1]}. ${parts.join(' ')}`;
    }
    case 'pie': case 'donut': {
      const total = spec.values.reduce<number>((a, v) => a + (v ?? 0), 0);
      const top = spec.labels.map((l, i) => [l, spec.values[i] ?? 0] as const).sort((a, b) => b[1] - a[1])[0];
      return `${head} Total ${formatValue(total, u)}. Largest: ${top[0]}, ${formatValue(top[1], u)} (${total ? Math.round(top[1] / total * 100) : 0}%).`;
    }
    case 'scatter': return `${head} ${spec.points.length} points.`;
    case 'heatmap': return `${head} ${spec.rows.length} rows by ${spec.columns.length} columns.`;
    case 'table': return `${head} ${spec.rows.length} rows, ${spec.columns.length} columns.`;
    case 'kpi': return `${head} ${spec.metrics.map(m => `${m.label} ${formatValue(m.value, m.unit)}${m.change != null && m.change !== 0 ? ` (${m.change > 0 ? 'up' : 'down'} ${formatValue(Math.abs(m.change), m.changeUnit)})` : ''}`).join('; ')}.`;
    case 'timeline': return `${head} ${spec.events.length} events from ${formatDate(spec.events[0].start)} to ${formatDate(Math.max(...spec.events.map(e => e.end ?? e.start)))}.`;
    case 'flow': return `${head} ${spec.nodes.length} steps: ${spec.nodes.map(n => n.label).join(', ')}.`;
    case 'map': return `${head} Values for ${spec.values.length} US states.`;
  }
}
