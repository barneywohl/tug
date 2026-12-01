import { escapeXml as esc, formatDate, formatNumber as fmt, wrapText } from './format';
import { cleanText, validateVizSpec } from './validate';
import type { ChartType, NormalizedVizSpec, RenderOptions } from './types';

const THEMES = {
  light: { bg: '#ffffff', ink: '#162e35', muted: '#566c73', grid: '#e5ecee', surface: '#f4f8f8', accent: '#087f76', colors: ['#087f76', '#5068c9', '#a85420', '#9562b5', '#246f93', '#b04565', '#657624', '#5a6676'] },
  dark: { bg: '#111e26', ink: '#eff6f6', muted: '#a5bbc3', grid: '#2d424b', surface: '#192c36', accent: '#5bdbbc', colors: ['#5bdbbc', '#a5b7ff', '#ffc078', '#c7a1ef', '#76caed', '#f8a1b8', '#c7d881', '#b7c9db'] },
};
const NAMES: Record<ChartType, string> = { bar: 'Bar chart', line: 'Line chart', area: 'Area chart', scatter: 'Scatter plot', donut: 'Donut chart', heatmap: 'Heatmap', timeline: 'Timeline', table: 'Comparison table', 'big-number': 'Key numbers', flow: 'Flow' };
const f = (n: number) => String(Math.round(n * 100) / 100);
const cut = (s: string, n: number) => s.length > n ? `${s.slice(0, n - 1)}…` : s;
const attrs = (values: Record<string, string | number>) => Object.entries(values).map(([k, v]) => `${k}="${esc(typeof v === 'number' ? f(v) : v)}"`).join(' ');
interface Context {
  spec: NormalizedVizSpec; w: number; p: number; y: number; theme: typeof THEMES.light;
  text: (s: string, x: number, y: number, size?: number, options?: Record<string, string | number>) => string;
  color: (i: number) => string;
}
function textBlock(c: Context, text: string, x: number, y: number, width: number, size = 13, maxLines = 100, options: Record<string, string | number> = {}): { svg: string; height: number } {
  const lines = wrapText(text, Math.max(1, Math.floor(width / (size * 0.56))));
  const shown = lines.slice(0, maxLines);
  if (lines.length > maxLines) shown[shown.length - 1] = `${shown[shown.length - 1].slice(0, -1)}…`;
  return { svg: shown.map((line, i) => c.text(line, x, y + i * size * 1.45, size, options)).join(''), height: shown.length * size * 1.45 };
}
function rect(x: number, y: number, width: number, height: number, fill: string, radius = 0, more: Record<string, string | number> = {}): string {
  return `<rect ${attrs({ x, y, width: Math.max(0, width), height: Math.max(0, height), rx: radius, fill, ...more })}/>`;
}
function line(x1: number, y1: number, x2: number, y2: number, stroke: string, more: Record<string, string | number> = {}): string {
  return `<line ${attrs({ x1, y1, x2, y2, stroke, ...more })}/>`;
}
function circle(x: number, y: number, r: number, fill: string, more: Record<string, string | number> = {}): string {
  return `<circle ${attrs({ cx: x, cy: y, r, fill, ...more })}/>`;
}
function titled(label: string, marks: string): string { return `<g><title>${esc(label)}</title>${marks}</g>`; }
function highlight(c: Context, index: number, label: string, series?: string): number {
  return c.spec.highlights.findIndex(h => (h.index === index || h.label === label) && (!h.series || h.series === series));
}
function badge(c: Context, index: number, x: number, y: number): string {
  return circle(x, y, 10, c.theme.ink) + c.text(String(index + 1), x, y + 3.5, 10, { fill: c.theme.bg, 'text-anchor': 'middle', 'font-weight': 700 });
}
function empty(c: Context): { svg: string; end: number } {
  return { svg: rect(c.p, c.y, c.w - c.p * 2, 132, c.theme.surface, 12) + c.text('No data to display', c.w / 2, c.y + 65, 17, { 'text-anchor': 'middle', 'font-weight': 600 }) + c.text('Add values to see this visualization.', c.w / 2, c.y + 90, 12, { fill: c.theme.muted, 'text-anchor': 'middle' }), end: c.y + 132 };
}
function domain(values: number[], zero: boolean): [number, number] {
  let min = Math.min(...values), max = Math.max(...values);
  if (zero) { min = Math.min(0, min); max = Math.max(0, max); }
  if (min === max) { const delta = Math.abs(min) * 0.1 || 1; min -= delta; max += delta; if (zero && values.every(v => v >= 0)) min = 0; }
  return [min, max];
}
function legend(c: Context, names: string[], y: number): { svg: string; end: number } {
  if (names.length < 2) return { svg: '', end: y };
  const columns = c.w < 540 ? 2 : Math.min(4, names.length), cellW = (c.w - 2 * c.p) / columns;
  const svg = names.map((name, i) => {
    const x = c.p + i % columns * cellW, ly = y + Math.floor(i / columns) * 25;
    return titled(name, circle(x + 4, ly - 4, 4, c.color(i)) + c.text(cut(name, Math.floor((cellW - 24) / 7)), x + 16, ly, 12, { fill: c.theme.muted }));
  }).join('');
  return { svg, end: y + Math.ceil(names.length / columns) * 25 };
}
/** Round axis steps (1, 2, 2.5, 5 x 10^n) so ticks read 0, 2, 4, 6, 8 instead of 0, 1.83, 3.65. */
export function niceTicks(lo: number, hi: number, count = 4): number[] {
  const raw = (hi - lo) / count, mag = 10 ** Math.floor(Math.log10(raw)), norm = raw / mag;
  const step = (norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 2.5 ? 2.5 : norm <= 5 ? 5 : 10) * mag;
  const start = Math.floor(lo / step + 1e-9) * step, end = Math.ceil(hi / step - 1e-9) * step;
  const ticks: number[] = [];
  for (let v = start, i = 0; v <= end + step / 2 && i < 12; v += step, i++) ticks.push(Math.abs(v) < step / 1e6 ? 0 : Number(v.toPrecision(12)));
  return ticks;
}
function cartesian(c: Context): { svg: string; end: number } {
  const { spec, w, p, theme: t } = c, labels = spec.data.labels ?? [], series = spec.data.series ?? [];
  const values = series.flatMap(s => s.values.filter((v): v is number => v !== null));
  if (!values.length || !labels.length) return empty(c);
  const key = legend(c, series.map(s => s.name), c.y + 5);
  const top = key.end + 14, bottom = top + (w < 540 ? 190 : 250);
  const axisUnits = (spec.units?.length ?? 0) <= 5 ? spec.units : '';
  const tickWidth = Math.max(...values.map(v => fmt(v, axisUnits, true).length));
  const left = p + Math.min(w < 540 ? 70 : 110, Math.max(38, tickWidth * 6.5)), right = w - p - 8;
  const [rawLo, rawHi] = domain(values, spec.type !== 'line'), ticks = niceTicks(rawLo, rawHi);
  const lo = ticks[0], hi = ticks[ticks.length - 1], y = (v: number) => bottom - (v - lo) / (hi - lo) * (bottom - top);
  const step = (right - left) / labels.length;
  const x = (i: number) => spec.type === 'bar' ? left + step * (i + 0.5) : labels.length === 1 ? (left + right) / 2 : left + i / (labels.length - 1) * (right - left);
  let svg = key.svg;
  for (const v of ticks) {
    const py = y(v);
    svg += line(left, py, right, py, t.grid) + c.text(fmt(v, axisUnits, true), left - 10, py + 4, 11, { fill: t.muted, 'text-anchor': 'end' });
  }
  if (lo < 0 && hi > 0) svg += line(left, y(0), right, y(0), t.muted, { 'stroke-opacity': 0.5 });
  const tickCount = Math.min(labels.length, Math.max(2, Math.floor((right - left) / 80)));
  const labelTicks = new Set(Array.from({ length: tickCount }, (_, i) => tickCount === 1 ? 0 : Math.round(i * (labels.length - 1) / (tickCount - 1))));
  labels.forEach((label, i) => {
    if (labelTicks.has(i)) svg += titled(label, c.text(cut(label, Math.max(5, Math.floor((right - left) / tickCount / 6.5))), x(i), bottom + 23, 11, { fill: t.muted, 'text-anchor': 'middle' }));
  });
  series.forEach((s, si) => {
    if (spec.type === 'bar') {
      const bw = step * 0.72 / series.length;
      s.values.forEach((v, i) => {
        if (v === null) return;
        const px = x(i) - step * 0.36 + si * bw, py = y(v), base = y(0);
        svg += titled(`${labels[i]}, ${s.name}: ${fmt(v, spec.units)}`, rect(px + 1, Math.min(py, base), Math.max(1, bw - 2), Math.max(1, Math.abs(base - py)), c.color(si), Math.min(4, bw / 4)));
        const h = highlight(c, i, labels[i], s.name);
        if (h >= 0) svg += badge(c, h, px + bw / 2, v >= 0 ? py - 13 : Math.min(bottom - 12, py + 13));
        // Direct value labels when there is room: one series, wide bars, no badge in the way.
        else if (series.length === 1 && bw >= 30 && labels.length <= 12) svg += c.text(fmt(v, spec.units, true), px + bw / 2, v >= 0 ? py - 8 : py + 16, 12, { fill: t.ink, 'text-anchor': 'middle', 'font-weight': 600 });
      });
    } else {
      // Break paths at missing data. Area series share a zero baseline; they are not stacked.
      const segments: { x: number; y: number; i: number; v: number }[][] = [];
      let segment: typeof segments[number] = [];
      s.values.forEach((v, i) => { if (v === null) { if (segment.length) segments.push(segment); segment = []; } else segment.push({ x: x(i), y: y(v), i, v }); });
      if (segment.length) segments.push(segment);
      for (const seg of segments) {
        const d = seg.map((pt, i) => `${i ? 'L' : 'M'}${f(pt.x)} ${f(pt.y)}`).join(' ');
        if (spec.type === 'area') svg += `<path d="${d} L${f(seg[seg.length - 1].x)} ${f(y(0))} L${f(seg[0].x)} ${f(y(0))} Z" fill="${c.color(si)}" fill-opacity="0.13"/>`;
        svg += `<path d="${d}" fill="none" stroke="${c.color(si)}" stroke-width="2.5" stroke-linejoin="round" stroke-linecap="round"/>`;
        for (const pt of seg) {
          const h = highlight(c, pt.i, labels[pt.i], s.name);
          svg += titled(`${labels[pt.i]}, ${s.name}: ${fmt(pt.v, spec.units)}`, circle(pt.x, pt.y, labels.length > 30 ? 2 : 3.5, c.color(si), { stroke: t.bg, 'stroke-width': 1.5 }));
          if (h >= 0) svg += badge(c, h, pt.x, pt.y - 17);
        }
      }
    }
  });
  return { svg, end: bottom + 32 };
}
function scatter(c: Context): { svg: string; end: number } {
  const points = c.spec.data.points ?? [];
  if (!points.length) return empty(c);
  const names = [...new Set(points.map(pt => pt.series))], key = legend(c, names, c.y + 5);
  const left = c.p + 64, right = c.w - c.p - 18, top = key.end + 16, bottom = top + (c.w < 540 ? 200 : 270);
  const [x0, x1] = domain(points.map(pt => pt.x), false), [y0, y1] = domain(points.map(pt => pt.y), false);
  const x = (v: number) => left + (v - x0) / (x1 - x0) * (right - left), y = (v: number) => bottom - (v - y0) / (y1 - y0) * (bottom - top);
  let svg = key.svg;
  for (let i = 0; i <= 4; i++) {
    const xv = x0 + (x1 - x0) * i / 4, yv = y0 + (y1 - y0) * i / 4;
    svg += line(left, y(yv), right, y(yv), c.theme.grid) + c.text(fmt(yv, (c.spec.units?.length ?? 0) <= 5 ? c.spec.units : '', true), left - 10, y(yv) + 4, 11, { fill: c.theme.muted, 'text-anchor': 'end' });
    svg += c.text(fmt(xv, '', true), x(xv), bottom + 24, 11, { fill: c.theme.muted, 'text-anchor': 'middle' });
  }
  points.forEach((pt, i) => {
    svg += titled(`${pt.label}, ${pt.series}: x ${fmt(pt.x)}, y ${fmt(pt.y, c.spec.units)}`, circle(x(pt.x), y(pt.y), 6, c.color(names.indexOf(pt.series)), { 'fill-opacity': 0.8, stroke: c.theme.bg, 'stroke-width': 1.5 }));
    const h = highlight(c, i, pt.label, pt.series);
    if (h >= 0) svg += badge(c, h, x(pt.x), y(pt.y) - 19);
  });
  return { svg, end: bottom + 34 };
}
function donut(c: Context): { svg: string; end: number } {
  const values = c.spec.data.series?.[0]?.values ?? [], labels = c.spec.data.labels ?? [];
  const total = values.reduce<number>((sum, v) => sum + (v ?? 0), 0);
  if (total <= 0) return empty(c);
  const wide = c.w >= 640, cx = wide ? c.p + (c.w - 2 * c.p) * 0.25 : c.w / 2, r = wide ? 102 : 88, cy = c.y + r + 10;
  let svg = '', angle = -Math.PI / 2;
  values.forEach((value, i) => {
    if (value === null || value <= 0) return;
    const delta = value / total * Math.PI * 2, next = angle + delta;
    const x = (a: number) => cx + r * Math.cos(a), y = (a: number) => cy + r * Math.sin(a);
    const d = delta >= Math.PI * 2 - 1e-8
      ? `M${f(cx)} ${f(cy - r)} A${r} ${r} 0 1 1 ${f(cx)} ${f(cy + r)} A${r} ${r} 0 1 1 ${f(cx)} ${f(cy - r)}`
      : `M${f(x(angle))} ${f(y(angle))} A${r} ${r} 0 ${delta > Math.PI ? 1 : 0} 1 ${f(x(next))} ${f(y(next))}`;
    svg += titled(`${labels[i]}: ${fmt(value, c.spec.units)} (${fmt(value / total * 100, '%')})`, `<path d="${d}" fill="none" stroke="${c.color(i)}" stroke-width="30"/>`);
    const h = highlight(c, i, labels[i], c.spec.data.series?.[0]?.name);
    if (h >= 0) svg += badge(c, h, cx + (r + 18) * Math.cos(angle + delta / 2), cy + (r + 18) * Math.sin(angle + delta / 2));
    angle = next;
  });
  const totalLabel = fmt(total, (c.spec.units?.length ?? 0) <= 3 ? c.spec.units : '', true);
  const totalSize = Math.min(c.w < 540 ? 25 : 29, (r * 2 - 50) / (totalLabel.length * 0.62));
  svg += c.text(totalLabel, cx, cy + 2, totalSize, { 'text-anchor': 'middle', 'font-weight': 650 }) + c.text('TOTAL', cx, cy + 24, 10, { 'text-anchor': 'middle', 'letter-spacing': 2, fill: c.theme.muted });
  const lx = wide ? c.w * 0.52 : c.p, ly = wide ? c.y + 18 : cy + r + 44;
  values.forEach((value, i) => {
    const py = ly + i * 32, available = c.w - c.p - lx;
    svg += circle(lx + 4, py - 4, 4, c.color(i)) + titled(labels[i], c.text(cut(labels[i], Math.max(7, Math.floor((available - 120) / 7))), lx + 18, py, 12));
    svg += c.text(value === null ? 'No data' : fmt(value / total * 100, '%'), c.w - c.p, py, 12, { 'text-anchor': 'end', 'font-weight': 600, fill: c.theme.muted });
  });
  return { svg, end: Math.max(cy + r + 20, ly + values.length * 32) };
}
function heatmap(c: Context): { svg: string; end: number } {
  const labels = c.spec.data.labels ?? [], series = c.spec.data.series ?? [], values = series.flatMap(s => s.values.filter((v): v is number => v !== null));
  if (!labels.length || !values.length) return empty(c);
  const [lo, hi] = domain(values, false), labelW = c.w < 540 ? 70 : 120, left = c.p + labelW;
  const cw = (c.w - c.p - left) / labels.length, ch = c.w < 540 ? 38 : 44, top = c.y + 28;
  let svg = '';
  const every = Math.max(1, Math.ceil(labels.length / Math.max(2, (c.w - left - c.p) / 68)));
  labels.forEach((label, i) => { if (i % every === 0) svg += titled(label, c.text(cut(label, Math.max(4, Math.floor(cw * every / 7))), left + (i + 0.5) * cw, c.y + 7, 11, { 'text-anchor': 'middle', fill: c.theme.muted })); });
  series.forEach((s, si) => {
    const y = top + si * ch;
    svg += titled(s.name, c.text(cut(s.name, Math.floor((labelW - 10) / 6.5)), left - 12, y + ch / 2 + 4, 11, { 'text-anchor': 'end', fill: c.theme.muted }));
    s.values.forEach((v, i) => {
      const x = left + i * cw, opacity = v === null ? 0 : 0.1 + 0.9 * (v - lo) / (hi - lo);
      svg += titled(`${s.name}, ${labels[i]}: ${fmt(v, c.spec.units)}`, rect(x + 1.5, y + 1.5, cw - 3, ch - 3, c.theme.surface, 4) + (v === null ? c.text('·', x + cw / 2, y + ch / 2 + 4, 13, { 'text-anchor': 'middle', fill: c.theme.muted }) : rect(x + 1.5, y + 1.5, cw - 3, ch - 3, c.theme.accent, 4, { 'fill-opacity': opacity })));
      // Numeric labels use a solid contrasting backing so dark and light themes remain legible.
      if (v !== null && cw >= 60) svg += rect(x + cw / 2 - 24, y + ch / 2 - 10, 48, 20, c.theme.bg, 5, { 'fill-opacity': 0.94 }) + c.text(cut(fmt(v, '', true), 7), x + cw / 2, y + ch / 2 + 4, 11, { 'text-anchor': 'middle' });
      const h = highlight(c, i, labels[i], s.name);
      if (h >= 0) svg += badge(c, h, x + cw / 2, y + ch / 2);
    });
  });
  const end = top + series.length * ch + 28;
  svg += c.text(`${fmt(lo, c.spec.units, true)}  →  ${fmt(hi, c.spec.units, true)}`, c.w - c.p, end, 11, { 'text-anchor': 'end', fill: c.theme.muted });
  return { svg, end: end + 8 };
}
function timeline(c: Context): { svg: string; end: number } {
  const events = c.spec.data.events ?? [];
  if (!events.length) return empty(c);
  const dates = events.flatMap(e => [Date.parse(e.start), Date.parse(e.end ?? e.start)]);
  let min = Math.min(...dates), max = Math.max(...dates);
  if (min === max) { min -= 86400000; max += 86400000; }
  const labelWidth = c.w < 540 ? 96 : 196, left = c.p + labelWidth, right = c.w - c.p - 10;
  const x = (date: string) => left + (Date.parse(date) - min) / (max - min) * (right - left), top = c.y + 32;
  let svg = '';
  for (let i = 0; i <= 2; i++) {
    const px = left + (right - left) * i / 2;
    svg += line(px, top - 9, px, top + events.length * 55, c.theme.grid) + c.text(formatDate(new Date(min + (max - min) * i / 2).toISOString()), px, c.y + 5, 10, { fill: c.theme.muted, 'text-anchor': i === 0 ? 'start' : i === 2 ? 'end' : 'middle' });
  }
  events.forEach((event, i) => {
    const py = top + i * 55 + 12, start = x(event.start), end = x(event.end ?? event.start);
    svg += textBlock(c, event.label, c.p, py, labelWidth - 16, 12, 2).svg;
    svg += titled(`${event.label}: ${formatDate(event.start)}${event.end ? ` to ${formatDate(event.end)}` : ''}${event.detail ? `. ${event.detail}` : ''}`, event.end && end > start ? rect(start, py - 9, Math.max(4, end - start), 16, c.color(i), 5) : circle(start, py - 1, 5, c.color(i)));
    const h = highlight(c, i, event.label);
    if (h >= 0) svg += badge(c, h, (start + end) / 2, py - 17);
  });
  return { svg, end: top + events.length * 55 + 2 };
}
function table(c: Context): { svg: string; end: number } {
  const columns = c.spec.data.columns ?? [], rows = c.spec.data.rows ?? [];
  if (!columns.length || !rows.length) return empty(c);
  // Wide comparisons become readable record cards on phones instead of tiny columns.
  if (c.w < 540 && columns.length > 3) {
    let svg = '', y = c.y;
    const width = c.w - c.p * 2, labelW = Math.min(95, width * 0.38);
    rows.forEach((row, ri) => {
      const value = (i: number) => row[i] === null ? 'No data' : typeof row[i] === 'number' ? fmt(row[i] as number) : String(row[i]);
      const heading = textBlock(c, value(0), c.p + 16, y + 26, width - 32, 14, 100, { 'font-weight': 650 });
      let contents = heading.svg, cy = y + 26 + heading.height + 8;
      for (let ci = 1; ci < columns.length; ci++) {
        const key = textBlock(c, columns[ci], c.p + 16, cy, labelW - 12, 11, 100, { fill: c.theme.muted });
        const cell = textBlock(c, value(ci), c.p + 16 + labelW, cy, width - labelW - 32, 12);
        contents += key.svg + cell.svg; cy += Math.max(key.height, cell.height) + 12;
      }
      svg += rect(c.p, y, width, cy - y, c.theme.surface, 10) + contents;
      const h = highlight(c, ri, String(row[0] ?? ''));
      if (h >= 0) svg += badge(c, h, c.w - c.p - 16, y + 18);
      y = cy + 14;
    });
    return { svg, end: y - 14 };
  }
  const cw = (c.w - c.p * 2) / columns.length, size = c.w < 540 ? 11 : 13;
  const chars = Math.max(4, Math.floor((cw - 20) / (size * 0.56)));
  const headerH = Math.max(...columns.map(s => wrapText(s, chars).length)) * size * 1.45 + 24;
  let svg = rect(c.p, c.y, c.w - c.p * 2, headerH, c.theme.surface, 8), y = c.y;
  columns.forEach((col, i) => { svg += textBlock(c, col, c.p + i * cw + 10, y + 22, cw - 20, size, 100, { 'font-weight': 650, fill: c.theme.muted }).svg; });
  y += headerH;
  rows.forEach((row, ri) => {
    const formatted = row.map(v => v === null ? 'No data' : typeof v === 'number' ? fmt(v, '', false) : v);
    const height = Math.max(...formatted.map(v => wrapText(v, chars).length)) * size * 1.45 + 26;
    const h = highlight(c, ri, String(row[0] ?? ''));
    if (ri % 2 === 1 || h >= 0) svg += rect(c.p, y, c.w - c.p * 2, height, c.theme.surface, 0);
    svg += line(c.p, y, c.w - c.p, y, c.theme.grid);
    formatted.forEach((value, ci) => {
      svg += textBlock(c, value, c.p + ci * cw + 10, y + 24, cw - 20, size, 100, { 'font-weight': ci === 0 ? 600 : 400 }).svg;
    });
    if (h >= 0) svg += badge(c, h, c.p - 10, y + 18);
    y += height;
  });
  return { svg, end: y };
}
function metrics(c: Context): { svg: string; end: number } {
  const metrics = c.spec.data.metrics ?? [];
  if (!metrics.length) return empty(c);
  const hasLongUnits = metrics.some(m => ((m.unit ?? c.spec.units)?.length ?? 0) > 5);
  const columns = c.w < 540 ? 1 : Math.min(3, metrics.length), gap = 14, cw = (c.w - 2 * c.p - (columns - 1) * gap) / columns, height = hasLongUnits ? 174 : 148;
  let svg = '';
  metrics.forEach((m, i) => {
    const x = c.p + i % columns * (cw + gap), y = c.y + Math.floor(i / columns) * (height + gap);
    const unit = m.unit ?? c.spec.units ?? '', longUnit = unit.length > 5;
    const value = fmt(m.value, longUnit ? '' : unit, true), size = Math.max(17, Math.min(36, (cw - 40) / (value.length * 0.63)));
    svg += rect(x, y, cw, height, c.theme.surface, 12) + rect(x + 20, y + 22, 22, 3, c.color(i), 1.5);
    svg += textBlock(c, m.label, x + 20, y + 49, cw - 40, 12, 2, { fill: c.theme.muted }).svg;
    svg += c.text(value, x + 20, y + 103, size, { 'font-weight': 650, 'letter-spacing': -0.5 });
    if (longUnit) svg += textBlock(c, unit, x + 20, y + 126, cw - 40, 11, 2, { fill: c.theme.muted }).svg;
    if (m.change !== undefined) svg += c.text(`${m.change > 0 ? '+' : ''}${fmt(m.change, '%')} change`, x + 20, y + (longUnit ? 158 : 128), 11, { fill: c.theme.muted });
    const h = highlight(c, i, m.label);
    if (h >= 0) svg += badge(c, h, x + cw - 18, y + 18);
  });
  return { svg, end: c.y + Math.ceil(metrics.length / columns) * (height + gap) - gap };
}
function flow(c: Context): { svg: string; end: number } {
  const nodes = c.spec.data.nodes ?? [], links = c.spec.data.links ?? [];
  if (!nodes.length) return empty(c);
  const bw = Math.min(400, c.w - 2 * c.p - 72), bh = 76, gap = 36, x = (c.w - bw - 56) / 2, top = c.y;
  let svg = '';
  links.forEach((l, i) => {
    const from = nodes.findIndex(n => n.id === l.from), to = nodes.findIndex(n => n.id === l.to);
    const y1 = top + from * (bh + gap), y2 = top + to * (bh + gap);
    const adjacent = to === from + 1;
    const px = adjacent ? x + bw / 2 : x + bw, startY = adjacent ? y1 + bh : y1 + bh / 2, endY = adjacent ? y2 - 6 : y2 + bh / 2;
    const lane = x + bw + 22 + i % 3 * 12;
    svg += `<path d="${adjacent ? `M${f(px)} ${f(startY)} L${f(px)} ${f(endY)}` : `M${f(px)} ${f(startY)} C${f(lane)} ${f(startY)} ${f(lane)} ${f(endY)} ${f(px + 5)} ${f(endY)}`}" fill="none" stroke="${c.theme.accent}" stroke-width="1.5" stroke-opacity="0.7"/>`;
    svg += `<path d="${adjacent ? `M${f(px - 4)} ${f(endY - 3)} l4 6 l4 -6` : `M${f(px + 8)} ${f(endY - 4)} l-6 4 l6 4`}" fill="none" stroke="${c.theme.accent}" stroke-width="1.5"/>`;
    if (l.label) svg += titled(l.label, c.text(cut(l.label, adjacent ? 20 : 10), adjacent ? px + 12 : Math.min(c.w - c.p, lane + 48), adjacent ? (startY + endY) / 2 + 4 : (startY + endY) / 2, 10, { fill: c.theme.muted, 'text-anchor': adjacent ? 'start' : 'end' }));
  });
  nodes.forEach((node, i) => {
    const y = top + i * (bh + gap);
    svg += rect(x, y, bw, bh, c.theme.surface, 10, { stroke: c.theme.grid }) + c.text(String(i + 1).padStart(2, '0'), x + 16, y + 27, 10, { fill: c.theme.accent, 'font-weight': 700 });
    svg += textBlock(c, node.label, x + 46, y + 28, bw - 62, 13, node.detail ? 1 : 2, { 'font-weight': 600 }).svg;
    if (node.detail) svg += textBlock(c, node.detail, x + 46, y + 49, bw - 62, 11, 2, { fill: c.theme.muted }).svg;
    const h = highlight(c, i, node.label);
    if (h >= 0) svg += badge(c, h, x - 12, y + bh / 2);
  });
  return { svg, end: top + nodes.length * (bh + gap) - gap };
}
const RENDERERS = { bar: cartesian, line: cartesian, area: cartesian, scatter, donut, heatmap, timeline, table, 'big-number': metrics, flow };

/** Data description for screen readers and the standalone export's text alternative. */
export function describeViz(spec: NormalizedVizSpec): string {
  const d = spec.data, parts: string[] = [NAMES[spec.type] + '.', spec.subtitle ?? ''];
  if (spec.type === 'bar' || spec.type === 'line' || spec.type === 'area' || spec.type === 'donut' || spec.type === 'heatmap') {
    for (const s of d.series ?? []) parts.push(`${s.name}: ${(d.labels ?? []).map((label, i) => `${label}: ${fmt(s.values[i], spec.units)}`).join('; ')}.`);
  } else if (spec.type === 'scatter') for (const p of d.points ?? []) parts.push(`${p.label}, ${p.series}: x ${fmt(p.x)}, y ${fmt(p.y, spec.units)}.`);
  else if (spec.type === 'table') for (const row of d.rows ?? []) parts.push(row.map((v, i) => `${d.columns?.[i]}: ${v === null ? 'No data' : v}`).join('; ') + '.');
  else if (spec.type === 'big-number') for (const m of d.metrics ?? []) parts.push(`${m.label}: ${fmt(m.value, m.unit ?? spec.units)}${m.change !== undefined ? `, change ${fmt(m.change, '%')}` : ''}.`);
  else if (spec.type === 'timeline') for (const e of d.events ?? []) parts.push(`${e.label}: ${formatDate(e.start)}${e.end ? ` to ${formatDate(e.end)}` : ''}${e.detail ? `. ${e.detail}` : ''}.`);
  else if (spec.type === 'flow') {
    for (const n of d.nodes ?? []) parts.push(`${n.label}${n.detail ? `: ${n.detail}` : ''}.`);
    for (const l of d.links ?? []) parts.push(`${d.nodes?.find(n => n.id === l.from)?.label} to ${d.nodes?.find(n => n.id === l.to)?.label}${l.label ? `: ${l.label}` : ''}.`);
  }
  parts.push(...spec.highlights.map((h, i) => `Highlight ${i + 1}: ${h.text}.`));
  if (spec.sourceNote) parts.push(`Source: ${spec.sourceNote}`);
  return parts.filter(Boolean).join(' ');
}

/** Pure, dependency-free, self-contained SVG. Every public render validates unknown input. */
export function renderVizSvg(input: unknown, options: RenderOptions = {}): string {
  const { spec } = validateVizSpec(input), w = Math.round(Math.max(320, Math.min(1600, Number(options.width) || 960)));
  const theme = THEMES[options.theme === 'dark' ? 'dark' : 'light'], p = w < 540 ? 24 : 40;
  const text: Context['text'] = (s, x, y, size = 13, more = {}) => `<text ${attrs({ x, y, 'font-size': size, fill: theme.ink, ...more })}>${esc(s)}</text>`;
  const c: Context = { spec, w, p, y: 0, theme, text, color: i => theme.colors[i % theme.colors.length] };
  const heading = NAMES[spec.type].toUpperCase() + (options.estimate ? '  ·  ESTIMATE' : '');
  let svg = text(heading, p, p + 8, 10, { fill: theme.accent, 'letter-spacing': 2, 'font-weight': 700 });
  const title = textBlock(c, spec.title, p, p + 44, w - p * 2, w < 540 ? 23 : 30, 5, { 'font-weight': 650, 'letter-spacing': -0.6 });
  svg += title.svg;
  let y = p + 44 + title.height;
  if (spec.subtitle) {
    const sub = textBlock(c, spec.subtitle, p, y + 5, w - p * 2, 13, 10, { fill: theme.muted });
    svg += sub.svg; y += sub.height + 7;
  }
  if (spec.units) { svg += text(`Units: ${spec.units}`, p, y + 5, 11, { fill: theme.muted }); y += 25; }
  c.y = y + 20;
  const plot = RENDERERS[spec.type](c);
  svg += plot.svg; y = plot.end + 25;
  if (spec.highlights.length) {
    svg += line(p, y, w - p, y, theme.grid); y += 26;
    spec.highlights.forEach((h, i) => {
      const note = textBlock(c, h.text, p + 28, y, w - p * 2 - 28, 12, 100, { fill: theme.muted });
      svg += badge(c, i, p + 9, y - 4) + note.svg; y += note.height + 13;
    });
  }
  if (spec.sourceNote) {
    svg += line(p, y, w - p, y, theme.grid); y += 23;
    const note = textBlock(c, `Source: ${spec.sourceNote}`, p, y, w - p * 2, 11, 100, { fill: theme.muted });
    svg += note.svg; y += note.height;
  }
  const h = Math.ceil(y + p - 8);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" role="img" aria-label="${esc(spec.title)}" style="display:block;width:100%;height:auto;max-width:100%;font-family:Inter,ui-sans-serif,system-ui,-apple-system,BlinkMacSystemFont,Segoe UI,sans-serif;font-variant-numeric:tabular-nums;color-scheme:${options.theme === 'dark' ? 'dark' : 'light'}"><title>${esc(spec.title)}</title><desc>${esc(cleanText((options.estimate ? 'Estimate. ' : '') + describeViz(spec), 100000))}</desc>${rect(0, 0, w, h, theme.bg, 16)}${svg}</svg>`;
}
