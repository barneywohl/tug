/** Table, key-number tiles, timeline and flow. */
import { useMemo, useState } from 'react';
import { layoutFlow } from './flow-layout';
import { fit, formatChange, formatDate, formatValue, textWidth } from './format';
import { parseNumber } from './normalize';
import { delay, monotonePath, Svg, type ChartProps } from './parts';
import type { FlowSpec, KpiSpec, TableSpec, TimelineSpec } from './spec';
import { seriesColor } from './theme';

/** A real HTML table: sortable headers, tabular numbers, a quiet data bar behind numeric cells. */
export function TableView({ spec, theme, animate }: ChartProps<TableSpec>) {
  const [sort, setSort] = useState<{ col: number; dir: 1 | -1 } | null>(null);
  const maxes = useMemo(() => spec.columns.map((c, i) => c.numeric ? Math.max(0, ...spec.rows.map(r => Math.abs(parseNumber(r[i]) ?? 0))) : 0), [spec]);
  const rows = useMemo(() => {
    if (!sort) return spec.rows.map((r, i) => ({ r, i }));
    const c = spec.columns[sort.col];
    return spec.rows.map((r, i) => ({ r, i })).sort((a, b) => {
      const va = a.r[sort.col], vb = b.r[sort.col];
      if (va == null) return 1; if (vb == null) return -1;
      const d = c.numeric ? (parseNumber(va) ?? 0) - (parseNumber(vb) ?? 0) : String(va).localeCompare(String(vb), undefined, { numeric: true });
      return d * sort.dir;
    });
  }, [spec, sort]);
  const click = (col: number) => setSort(s => s?.col === col ? (s.dir === -1 ? { col, dir: 1 } : null) : { col, dir: spec.columns[col].numeric ? -1 : 1 });
  return <div className="tve-table-wrap">
    <table className="tve-table">
      <thead><tr>{spec.columns.map((c, i) => <th key={i} scope="col" className={c.numeric ? 'num' : undefined} aria-sort={sort?.col === i ? (sort.dir === 1 ? 'ascending' : 'descending') : 'none'}>
        <button type="button" onClick={() => click(i)}>{c.name}<span className="tve-sort" aria-hidden="true">{sort?.col === i ? (sort.dir === 1 ? '↑' : '↓') : ''}</span></button>
      </th>)}</tr></thead>
      <tbody>{rows.map(({ r, i }, k) => <tr key={i} className={animate ? 'tve-row' : undefined} style={animate ? delay(k, rows.length, 30, 300) : undefined}>
        {r.map((v, ci) => {
          const col = spec.columns[ci];
          if (!col.numeric) return ci === 0 ? <th key={ci} scope="row">{v ?? <span className="tve-nodata">No data</span>}</th> : <td key={ci}>{v ?? <span className="tve-nodata">No data</span>}</td>;
          const n = parseNumber(v);
          const share = n != null && maxes[ci] ? Math.abs(n) / maxes[ci] : 0;
          return <td key={ci} className="num">
            {n != null && <span className="tve-databar" style={{ width: `${share * 100}%`, background: theme.series[0] }} aria-hidden="true"/>}
            <span className="tve-cell">{v == null ? <span className="tve-nodata">No data</span> : typeof v === 'number' ? formatValue(v, col.unit) : v}</span>
          </td>;
        })}
      </tr>)}</tbody>
    </table>
  </div>;
}

/** Key numbers: big figure, label, change chip (color by whether up is good), optional sparkline. */
export function KpiTiles({ spec, theme, animate }: ChartProps<KpiSpec>) {
  return <div className="tve-kpis" data-count={spec.metrics.length}>
    {spec.metrics.map((m, i) => {
      // Green or red only when the model said which way is good; otherwise the chip stays neutral.
      const good = m.change == null || m.change === 0 || !m.goodWhen ? null : (m.change > 0) === (m.goodWhen === 'up');
      const trend = m.trend?.filter((v): v is number => v != null) ?? [];
      return <div key={i} className={`tve-kpi${animate ? ' tve-rise' : ''}`} style={animate ? delay(i, spec.metrics.length, 60) : undefined}>
        <div className="tve-kpi-label">{m.label}</div>
        <div className="tve-kpi-value" style={{ fontFamily: theme.display }}>{formatValue(m.value, m.unit, Math.abs(m.value ?? 0) >= 1e5)}</div>
        <div className="tve-kpi-foot">
          {m.change != null && <span className="tve-chip" data-good={good == null ? 'flat' : good ? 'yes' : 'no'}>
            <span aria-hidden="true">{m.change > 0 ? '▲' : m.change < 0 ? '▼' : '•'}</span>{formatChange(m.change, m.changeUnit)}<span className="sr-only">{good == null ? '' : good ? ', better' : ', worse'}</span>
          </span>}
          {m.changeLabel && <span className="tve-kpi-vs">{m.changeLabel}</span>}
        </div>
        {trend.length >= 2 && <Spark values={m.trend!} color={seriesColor(theme, 0)} muted={theme.axis} animate={animate}/>}
      </div>;
    })}
  </div>;
}

function Spark({ values, color, muted, animate }: { values: (number | null)[]; color: string; muted: string; animate: boolean }) {
  const w = 120, h = 28;
  const nums = values.filter((v): v is number => v != null);
  const lo = Math.min(...nums), hi = Math.max(...nums);
  const pts = values.map((v, i) => v == null ? null : { x: 2 + i / (values.length - 1) * (w - 6), y: h - 3 - (v - lo) / (hi - lo || 1) * (h - 6) }).filter(Boolean) as { x: number; y: number }[];
  const last = pts[pts.length - 1];
  return <svg className="tve-spark" width={w} height={h} viewBox={`0 0 ${w} ${h}`} aria-hidden="true">
    <line x1={0} x2={w} y1={h - 1} y2={h - 1} stroke={muted} strokeWidth={1} opacity={0.5}/>
    <path d={monotonePath(pts)} fill="none" stroke={color} strokeWidth={1.75} strokeLinecap="round" pathLength={1} className="tve-draw" style={animate ? { animationDelay: '200ms' } : undefined}/>
    {last && <circle cx={last.x} cy={last.y} r={3} fill={color}/>}
  </svg>;
}

/** Timeline: one row per event (grouped rows share a color), bars for spans, diamonds for moments. */
export function Timeline({ spec, theme, width, animate, onTip }: ChartProps<TimelineSpec>) {
  const [active, setActive] = useState<number | null>(null);
  const groups = [...new Set(spec.events.map(e => e.group ?? ''))];
  const min = Math.min(...spec.events.map(e => e.start)), max0 = Math.max(...spec.events.map(e => e.end ?? e.start));
  const span = max0 - min || 86400000;
  const lo = min - span * 0.02, hi = max0 + span * 0.04;
  const narrow = width < 520;
  const labelW = narrow ? Math.min(120, width * 0.34) : Math.min(220, Math.max(...spec.events.map(e => textWidth(e.label, 12))) + 12);
  const left = 12 + labelW, right = width - 16, top = 28, rowH = 30;
  const height = top + spec.events.length * rowH + 8;
  const X = (t: number) => left + (t - lo) / (hi - lo) * (right - left);
  const ticks = timeTicks(lo, hi, narrow ? 3 : 7);
  const show = (i: number | null) => {
    setActive(i);
    if (i == null) return onTip(null);
    const e = spec.events[i];
    const days = e.end ? Math.round((e.end - e.start) / 86400000) : 0;
    onTip({ x: X(e.end ? (e.start + e.end) / 2 : e.start), y: top + i * rowH, title: e.label, rows: [
      { color: seriesColor(theme, groups.indexOf(e.group ?? '')), label: e.end ? 'From' : 'When', value: formatDate(e.start, !spec.dateOnly) },
      ...(e.end ? [{ label: 'To', value: formatDate(e.end, !spec.dateOnly) }, ...(spec.dateOnly && days > 0 ? [{ label: 'Length', value: `${days} day${days === 1 ? '' : 's'}` }] : [])] : []),
      ...(e.group ? [{ label: 'Group', value: e.group }] : []),
    ], note: e.detail });
  };
  return <Svg width={width} height={height} theme={theme} label={spec.title ?? 'Timeline'} focusable onLeave={() => show(null)}
    onKeyDown={ev => { const n = spec.events.length; const next = ev.key === 'Home' ? 0 : ev.key === 'End' ? n - 1 : ev.key === 'ArrowDown' ? Math.min(n - 1, (active ?? -1) + 1) : ev.key === 'ArrowUp' ? Math.max(0, (active ?? n) - 1) : null; if (next != null) { ev.preventDefault(); show(next); } }}>
    <g aria-hidden="true">{ticks.map(t => <g key={t}>
      <line x1={X(t)} x2={X(t)} y1={top - 6} y2={height - 6} stroke={theme.grid} shapeRendering="crispEdges"/>
      <text x={X(t)} y={top - 12} fontSize={11} fill={theme.muted} textAnchor="middle">{hi - lo > 300 * 86400000 ? formatDate(t, false, hi - lo) : formatDate(t).replace(/ \d{4}$/, '')}</text>
    </g>)}</g>
    {active != null && <rect x={4} y={top + active * rowH} width={width - 8} height={rowH} rx={6} fill={theme.surface}/>}
    {spec.events.map((e, i) => {
      const cy = top + i * rowH + rowH / 2, color = seriesColor(theme, groups.indexOf(e.group ?? ''));
      return <g key={i} aria-hidden="true" opacity={active != null && active !== i ? 0.5 : 1}>
        <text x={left - 10} y={cy + 4} fontSize={12} fill={theme.ink2} textAnchor="end">{fit(e.label, labelW - 6, 12)}</text>
        {e.end
          ? <rect x={X(e.start)} y={cy - 7} width={Math.max(6, X(e.end) - X(e.start))} height={14} rx={5} fill={color} className="tve-barx" style={animate ? delay(i, spec.events.length) : undefined}/>
          : <path d={`M${X(e.start)} ${cy - 7}l7 7l-7 7l-7 -7z`} fill={color} stroke={theme.bg} strokeWidth={2} className="tve-pop" style={animate ? delay(i, spec.events.length) : undefined}/>}
      </g>;
    })}
    <g className="tve-hit">{spec.events.map((_, i) => <rect key={i} x={0} y={top + i * rowH} width={width} height={rowH} fill="transparent" onMouseEnter={() => show(i)}/>)}</g>
  </Svg>;
}

function timeTicks(lo: number, hi: number, count: number): number[] {
  const DAY = 86400000;
  const steps = [DAY, 7 * DAY, 14 * DAY, 30.44 * DAY, 91.31 * DAY, 182.6 * DAY, 365.25 * DAY, 730.5 * DAY, 1826 * DAY, 3652 * DAY];
  const step = steps.find(s => (hi - lo) / s <= count) ?? steps[steps.length - 1];
  const out: number[] = [];
  const d0 = new Date(lo);
  let t: number;
  if (step >= 365 * DAY) t = Date.UTC(d0.getUTCFullYear() + 1, 0, 1);
  else if (step >= 30 * DAY) t = Date.UTC(d0.getUTCFullYear(), d0.getUTCMonth() + 1, 1);
  else t = Math.ceil(lo / DAY) * DAY;
  for (let i = 0; t <= hi && i < 12; i++) {
    out.push(t);
    if (step >= 365 * DAY) t = Date.UTC(new Date(t).getUTCFullYear() + Math.round(step / (365.25 * DAY)), 0, 1);
    else if (step >= 30 * DAY) t = Date.UTC(new Date(t).getUTCFullYear(), new Date(t).getUTCMonth() + Math.round(step / (30.44 * DAY)), 1);
    else t += step;
  }
  return out;
}

/** Flow: layered boxes with curved arrows. Hover a step to light its connections. */
export function Flow({ spec, theme, width, animate }: ChartProps<FlowSpec>) {
  const [active, setActive] = useState<string | null>(null);
  const narrow = width < 520;
  const L = useMemo(() => layoutFlow(spec.nodes, spec.edges, { width, direction: narrow ? 'TB' : spec.direction, nodeW: narrow ? 150 : 170, nodeH: n => n.detail ? 58 : 42 }), [spec, width, narrow]);
  const byId = new Map(spec.nodes.map(n => [n.id, n]));
  const lit = (e: { from: string; to: string }) => active == null || e.from === active || e.to === active;
  const mid = `tve-arrow-${theme.name}`;
  // A layer wider than the card scrolls inside it rather than squeezing boxes to nothing.
  return <div className={L.width > width ? 'tve-scroll' : undefined}><Svg width={L.width} height={L.height} theme={theme} label={spec.title ?? 'Flow'} style={L.width > width ? { width: L.width, maxWidth: 'none' } : undefined}>
    <defs><marker id={mid} viewBox="0 0 10 10" refX="7" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M1 1L8 5L1 9" fill="none" stroke={theme.muted} strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"/></marker></defs>
    <g aria-hidden="true">{L.edges.map((e, k) => <g key={k} opacity={lit(e) ? 1 : 0.25}>
      <path d={e.d} fill="none" stroke={active && lit(e) ? theme.accent : theme.axis} strokeWidth={active && lit(e) ? 2 : 1.5} strokeDasharray={e.back ? '4 4' : undefined} markerEnd={`url(#${mid})`} pathLength={e.back ? undefined : 1} className={e.back ? 'tve-fade' : 'tve-draw'} style={animate ? { animationDelay: `${Math.min(200 + k * 30, 700)}ms` } : undefined}/>
      {e.label && <g className="tve-fade" style={animate ? { animationDelay: '600ms' } : undefined}>
        <rect x={e.mx - textWidth(e.label, 10.5) / 2 - 6} y={e.my - 9} width={textWidth(e.label, 10.5) + 12} height={18} rx={9} fill={theme.bg} stroke={theme.grid}/>
        <text x={e.mx} y={e.my + 4} fontSize={10.5} textAnchor="middle" fill={theme.ink2}>{e.label}</text>
      </g>}
    </g>)}</g>
    {L.nodes.map(p => {
      const n = byId.get(p.id)!;
      const first = !spec.edges.some(e => e.to === p.id), last = !spec.edges.some(e => e.from === p.id);
      const on = active === p.id;
      return <g key={p.id} className="tve-rise" style={animate ? delay(p.layer, Math.max(...L.nodes.map(q => q.layer)) + 1, 90, 450) : undefined}
        onMouseEnter={() => setActive(p.id)} onMouseLeave={() => setActive(null)} tabIndex={0} onFocus={() => setActive(p.id)} onBlur={() => setActive(null)} role="group" aria-label={`${n.label}${n.detail ? `. ${n.detail}` : ''}`}>
        <rect x={p.x} y={p.y} width={p.w} height={p.h} rx={10} fill={first || last ? theme.surface : theme.bg} stroke={on ? theme.accent : first || last ? theme.axis : theme.grid} strokeWidth={on ? 2 : 1}/>
        {(first || last) && <rect x={p.x} y={p.y + 10} width={3} height={p.h - 20} rx={1.5} fill={theme.accent}/>}
        <text x={p.x + 14} y={p.y + (n.detail ? 22 : p.h / 2 + 4.5)} fontSize={12.5} fontWeight={600} fill={theme.ink}>{fit(n.label, p.w - 22, 12.5)}</text>
        {n.detail && <text x={p.x + 14} y={p.y + 40} fontSize={11} fill={theme.muted}>{fit(n.detail, p.w - 22, 11)}</text>}
      </g>;
    })}
  </Svg></div>;
}
