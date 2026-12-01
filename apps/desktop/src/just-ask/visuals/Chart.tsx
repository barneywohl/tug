import { forwardRef, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { formatValue, niceTicks, type ChartSpec } from './chart-spec';

/** Categorical slots, fixed order (validated palette, light and dark steps live in CSS). */
const color = (i: number) => `var(--tv-c${(i % 8) + 1})`;
const H = 260;
const PIE_H = 220;

type Tip = { x: number; y: number; title: string; rows: { name: string; value: string; i: number }[] } | null;

const useIsoLayoutEffect = typeof window === 'undefined' ? useEffect : useLayoutEffect;

function useWidth(ref: React.RefObject<HTMLElement>, fallback = 560) {
  const [width, setWidth] = useState(fallback);
  useIsoLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => { const w = Math.round(el.getBoundingClientRect().width); if (w > 0) setWidth(w); };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [ref]);
  return width;
}

/** Chart drawn as plain SVG from a validated spec. The SVG is also what Copy image uses. */
export const Chart = forwardRef<SVGSVGElement, { spec: ChartSpec }>(function Chart({ spec }, svgRef) {
  const box = useRef<HTMLDivElement>(null);
  const width = Math.max(280, useWidth(box));
  const [tip, setTip] = useState<Tip>(null);
  const names = spec.type === 'scatter' ? spec.points.map(p => p.name) : spec.type === 'pie' || spec.type === 'donut' ? spec.labels : spec.series.map(s => s.name);
  const legend = spec.type === 'pie' || spec.type === 'donut' ? null : names.length > 1 ? names : null;
  const body = spec.type === 'pie' || spec.type === 'donut'
    ? <Pie spec={spec} width={width} setTip={setTip} ref={svgRef}/>
    : spec.type === 'scatter'
      ? <Scatter spec={spec} width={width} setTip={setTip} ref={svgRef}/>
      : <Cartesian spec={spec} width={width} setTip={setTip} ref={svgRef}/>;
  return <div className="tv-chart" ref={box} onMouseLeave={() => setTip(null)}>
    {legend && <ul className="tv-legend" aria-label="Legend">{legend.map((n, i) => <li key={i}><i style={{ background: color(i) }} aria-hidden="true"/>{n}</li>)}</ul>}
    {body}
    {tip && <div className="tv-tip" role="status" style={{ left: Math.min(Math.max(tip.x, 70), width - 70), top: tip.y }}>
      <b>{tip.title}</b>
      {tip.rows.map(r => <span key={r.i}><i style={{ background: color(r.i) }} aria-hidden="true"/>{r.name}<em>{r.value}</em></span>)}
    </div>}
    <DataTable spec={spec}/>
  </div>;
});

type Props = { spec: ChartSpec; width: number; setTip: (t: Tip) => void };

function axisTitle(spec: ChartSpec, width: number, height: number, pad: { l: number; b: number }): ReactNode {
  return <>
    {spec.xLabel && <text className="tv-axis-title" x={pad.l + (width - pad.l - 12) / 2} y={height - 4} textAnchor="middle">{spec.xLabel}</text>}
    {spec.yLabel && <text className="tv-axis-title" transform={`translate(12 ${(height - pad.b) / 2}) rotate(-90)`} textAnchor="middle">{spec.yLabel}</text>}
  </>;
}

const Cartesian = forwardRef<SVGSVGElement, Props>(function Cartesian({ spec, width, setTip }, ref) {
  const n = spec.labels.length;
  const horizontal = spec.type === 'bar' && (spec.horizontal || (n > 4 && Math.max(...spec.labels.map(l => l.length)) * n * 6.5 > width * 0.9));
  const stacked = spec.stacked && spec.series.length > 1 && (spec.type === 'bar' || spec.type === 'area');
  const totals = spec.labels.map((_, i) => spec.series.reduce((sum, s) => sum + Math.max(0, s.values[i] ?? 0), 0));
  const all = stacked ? totals : spec.series.flatMap(s => s.values.filter((v): v is number => v != null));
  const lo = Math.min(0, ...all), hi = Math.max(0, ...all);
  const ticks = niceTicks(spec.type === 'line' && lo >= 0 ? Math.min(...all) : lo, hi);
  const min = spec.type === 'line' && lo >= 0 ? Math.min(ticks[0], Math.min(...all)) : Math.min(0, ticks[0]);
  const max = ticks[ticks.length - 1];
  const labelW = horizontal ? Math.min(160, Math.max(...spec.labels.map(l => l.length)) * 6.8 + 12) : 0;
  const tickW = Math.max(...ticks.map(t => formatValue(t, spec.unit, true).length)) * 7 + 14;
  const pad = { l: (horizontal ? labelW : tickW) + (spec.yLabel ? 18 : 0), r: 16, t: 12, b: (spec.xLabel ? 44 : 28) };
  const height = horizontal ? Math.max(H * 0.6, n * Math.max(22, 14 * spec.series.length) + pad.t + pad.b + 8) : H;
  const plotW = width - pad.l - pad.r, plotH = height - pad.t - pad.b;
  const valueAt = (v: number) => horizontal ? pad.l + ((v - min) / (max - min || 1)) * plotW : pad.t + plotH - ((v - min) / (max - min || 1)) * plotH;
  const band = (horizontal ? plotH : plotW) / Math.max(1, n);
  const bandStart = (i: number) => (horizontal ? pad.t : pad.l) + i * band;
  const every = Math.max(1, Math.ceil(n / Math.max(2, Math.floor(plotW / 64))));
  const tipFor = (i: number, x: number, y: number) => setTip({ x, y, title: spec.labels[i], rows: spec.series.flatMap((s, si) => s.values[i] == null ? [] : [{ name: s.name, i: si, value: formatValue(s.values[i] as number, spec.unit) }]) });
  const zero = valueAt(Math.max(min, 0));

  const marks: ReactNode[] = [];
  if (spec.type === 'bar') {
    const groups = stacked ? 1 : spec.series.length;
    const inner = band * 0.72;
    const bar = Math.max(2, inner / groups - (groups > 1 ? 2 : 0));
    spec.labels.forEach((_, i) => {
      let acc = 0;
      spec.series.forEach((s, si) => {
        const v = s.values[i];
        if (v == null) return;
        const from = stacked ? acc : 0;
        const to = stacked ? acc + Math.max(0, v) : v;
        if (stacked) acc = to;
        const a = valueAt(from), b = valueAt(to);
        const offset = bandStart(i) + (band - inner) / 2 + (stacked ? 0 : si * (bar + 2));
        const size = stacked ? inner : bar;
        const r = Math.min(4, size / 2);
        marks.push(horizontal
          ? <rect key={`${i}-${si}`} className="tv-mark" x={Math.min(a, b)} y={offset} width={Math.max(1, Math.abs(b - a))} height={size} rx={r} fill={color(si)}/>
          : <rect key={`${i}-${si}`} className="tv-mark" x={offset} y={Math.min(a, b)} width={size} height={Math.max(1, Math.abs(b - a))} rx={r} fill={color(si)}/>);
      });
    });
  } else {
    const xAt = (i: number) => pad.l + (n === 1 ? plotW / 2 : (i / (n - 1)) * plotW);
    let base = spec.labels.map(() => 0);
    spec.series.forEach((s, si) => {
      const tops = s.values.map((v, i) => v == null ? null : stacked ? base[i] + Math.max(0, v) : v);
      const pts = tops.map((v, i) => v == null ? null : [xAt(i), valueAt(v)] as const);
      const segments: (readonly [number, number])[][] = [[]];
      pts.forEach(p => { if (p) segments[segments.length - 1].push(p); else if (segments[segments.length - 1].length) segments.push([]); });
      segments.filter(seg => seg.length).forEach((seg, k) => {
        const line = seg.map((p, j) => `${j ? 'L' : 'M'}${p[0].toFixed(1)},${p[1].toFixed(1)}`).join('');
        if (spec.type === 'area') {
          const bottom = seg.map(p => { const i = pts.findIndex(q => q && q[0] === p[0]); return [p[0], stacked ? valueAt(base[i]) : zero] as const; }).reverse();
          marks.push(<path key={`a${si}-${k}`} d={`${line}${bottom.map(p => `L${p[0].toFixed(1)},${p[1].toFixed(1)}`).join('')}Z`} fill={color(si)} opacity={stacked ? 0.85 : 0.22}/>);
        }
        marks.push(<path key={`l${si}-${k}`} d={line} fill="none" stroke={color(si)} strokeWidth={2} strokeLinejoin="round" strokeLinecap="round"/>);
      });
      if (n <= 24) pts.forEach((p, i) => p && marks.push(<circle key={`p${si}-${i}`} cx={p[0]} cy={p[1]} r={3} fill={color(si)} stroke="var(--tv-surface)" strokeWidth={2}/>));
      if (stacked) base = base.map((b, i) => b + Math.max(0, s.values[i] ?? 0));
    });
  }

  const hits = spec.labels.map((_, i) => {
    if (spec.type === 'bar') {
      const s = bandStart(i);
      return horizontal
        ? <rect key={i} className="tv-hit" x={pad.l} y={s} width={plotW} height={band} onMouseMove={() => tipFor(i, pad.l + plotW / 2, s + band)}/>
        : <rect key={i} className="tv-hit" x={s} y={pad.t} width={band} height={plotH} onMouseMove={() => tipFor(i, s + band / 2, pad.t + 4)}/>;
    }
    const x = pad.l + (n === 1 ? plotW / 2 : (i / (n - 1)) * plotW);
    const w = n === 1 ? plotW : plotW / (n - 1);
    return <rect key={i} className="tv-hit" x={x - w / 2} y={pad.t} width={w} height={plotH} onMouseMove={() => tipFor(i, x, pad.t + 4)}/>;
  });

  return <svg ref={ref} className="tv-svg" width={width} height={height} viewBox={`0 0 ${width} ${height}`} role="img" aria-label={spec.title ?? 'Chart'} xmlns="http://www.w3.org/2000/svg">
    {ticks.map(t => { const p = valueAt(t); return horizontal
      ? <g key={t}><line className={t === 0 ? 'tv-zero' : 'tv-grid'} x1={p} x2={p} y1={pad.t} y2={pad.t + plotH}/><text className="tv-tick" x={p} y={height - pad.b + 16} textAnchor="middle">{formatValue(t, spec.unit, true)}</text></g>
      : <g key={t}><line className={t === 0 ? 'tv-zero' : 'tv-grid'} x1={pad.l} x2={pad.l + plotW} y1={p} y2={p}/><text className="tv-tick" x={pad.l - 8} y={p + 4} textAnchor="end">{formatValue(t, spec.unit, true)}</text></g>; })}
    {spec.labels.map((l, i) => {
      if (horizontal) return <text key={i} className="tv-tick tv-cat" x={pad.l - 8} y={bandStart(i) + band / 2 + 4} textAnchor="end">{l.length > 22 ? `${l.slice(0, 21)}…` : l}</text>;
      if (i % every) return null;
      const x = spec.type === 'bar' ? bandStart(i) + band / 2 : pad.l + (n === 1 ? plotW / 2 : (i / (n - 1)) * plotW);
      return <text key={i} className="tv-tick tv-cat" x={x} y={pad.t + plotH + 18} textAnchor="middle">{l.length > 14 ? `${l.slice(0, 13)}…` : l}</text>;
    })}
    {marks}
    {axisTitle(spec, width, height, pad)}
    {hits}
  </svg>;
});

const Pie = forwardRef<SVGSVGElement, Props>(function Pie({ spec, width, setTip }, ref) {
  const values = spec.series[0].values.map(v => Math.max(0, v ?? 0));
  const total = values.reduce((a, b) => a + b, 0);
  const r = PIE_H / 2 - 12;
  const cx = Math.min(width / 2, r + 24), cy = PIE_H / 2;
  const inner = spec.type === 'donut' ? r * 0.58 : 0;
  let angle = -Math.PI / 2;
  const arcs = values.map((v, i) => {
    const sweep = (v / total) * Math.PI * 2;
    const a0 = angle, a1 = angle + sweep;
    angle = a1;
    if (v <= 0) return null;
    const large = sweep > Math.PI ? 1 : 0;
    const p = (a: number, rad: number) => `${(cx + rad * Math.cos(a)).toFixed(2)},${(cy + rad * Math.sin(a)).toFixed(2)}`;
    const d = sweep >= Math.PI * 2 - 1e-6
      ? `M${cx - r},${cy}a${r},${r} 0 1,0 ${r * 2},0a${r},${r} 0 1,0 ${-r * 2},0Z`
      : inner
        ? `M${p(a0, r)}A${r},${r} 0 ${large} 1 ${p(a1, r)}L${p(a1, inner)}A${inner},${inner} 0 ${large} 0 ${p(a0, inner)}Z`
        : `M${cx},${cy}L${p(a0, r)}A${r},${r} 0 ${large} 1 ${p(a1, r)}Z`;
    const mid = (a0 + a1) / 2;
    return <path key={i} className="tv-mark" d={d} fill={color(i)} stroke="var(--tv-surface)" strokeWidth={2}
      onMouseMove={() => setTip({ x: cx + (r * 0.6) * Math.cos(mid), y: cy + (r * 0.6) * Math.sin(mid) - 30, title: spec.labels[i], rows: [{ name: formatValue(v, spec.unit), value: `${((v / total) * 100).toFixed(v / total < 0.1 ? 1 : 0)}%`, i }] })}/>;
  });
  const lx = cx + r + 28;
  const rowH = Math.min(24, (PIE_H - 16) / Math.max(1, values.length));
  return <svg ref={ref} className="tv-svg" width={width} height={PIE_H} viewBox={`0 0 ${width} ${PIE_H}`} role="img" aria-label={spec.title ?? 'Pie chart'} xmlns="http://www.w3.org/2000/svg">
    {arcs}
    {inner > 0 && <text className="tv-total" x={cx} y={cy + 6} textAnchor="middle">{formatValue(total, spec.unit, true)}</text>}
    {lx + 120 < width && spec.labels.map((l, i) => <g key={i} transform={`translate(${lx} ${PIE_H / 2 - (values.length * rowH) / 2 + i * rowH + rowH / 2})`}>
      <rect x={0} y={-5} width={10} height={10} rx={3} fill={color(i)}/>
      <text className="tv-legend-text" x={18} y={4}>{l.length > 28 ? `${l.slice(0, 27)}…` : l}</text>
      <text className="tv-legend-value" x={Math.min(width - lx - 8, 260)} y={4} textAnchor="end">{`${formatValue(values[i], spec.unit, true)}  ${Math.round((values[i] / total) * 100)}%`}</text>
    </g>)}
  </svg>;
});

const Scatter = forwardRef<SVGSVGElement, Props>(function Scatter({ spec, width, setTip }, ref) {
  const xs = spec.points.flatMap(s => s.points.map(p => p[0])), ys = spec.points.flatMap(s => s.points.map(p => p[1]));
  const xt = niceTicks(Math.min(...xs), Math.max(...xs)), yt = niceTicks(Math.min(...ys), Math.max(...ys));
  const tickW = Math.max(...yt.map(t => formatValue(t, spec.unit, true).length)) * 7 + 14;
  const pad = { l: tickW + (spec.yLabel ? 18 : 0), r: 16, t: 12, b: spec.xLabel ? 44 : 28 };
  const plotW = width - pad.l - pad.r, plotH = H - pad.t - pad.b;
  const X = (v: number) => pad.l + ((v - xt[0]) / (xt[xt.length - 1] - xt[0] || 1)) * plotW;
  const Y = (v: number) => pad.t + plotH - ((v - yt[0]) / (yt[yt.length - 1] - yt[0] || 1)) * plotH;
  return <svg ref={ref} className="tv-svg" width={width} height={H} viewBox={`0 0 ${width} ${H}`} role="img" aria-label={spec.title ?? 'Scatter chart'} xmlns="http://www.w3.org/2000/svg">
    {yt.map(t => <g key={`y${t}`}><line className="tv-grid" x1={pad.l} x2={pad.l + plotW} y1={Y(t)} y2={Y(t)}/><text className="tv-tick" x={pad.l - 8} y={Y(t) + 4} textAnchor="end">{formatValue(t, spec.unit, true)}</text></g>)}
    {xt.map(t => <text key={`x${t}`} className="tv-tick" x={X(t)} y={pad.t + plotH + 18} textAnchor="middle">{formatValue(t, undefined, true)}</text>)}
    {spec.points.map((s, si) => s.points.map((p, i) => <circle key={`${si}-${i}`} className="tv-dot" cx={X(p[0])} cy={Y(p[1])} r={4.5} fill={color(si)} stroke="var(--tv-surface)" strokeWidth={2}
      onMouseMove={() => setTip({ x: X(p[0]), y: Y(p[1]) - 64, title: s.name, rows: [{ name: spec.xLabel ?? 'x', value: formatValue(p[0]), i: si }, { name: spec.yLabel ?? 'y', value: formatValue(p[1], spec.unit), i: si }] })}/>))}
    {axisTitle(spec, width, H, pad)}
  </svg>;
});

/** The same numbers as a table, for screen readers. */
function DataTable({ spec }: { spec: ChartSpec }) {
  if (spec.type === 'scatter') return <table className="tv-sr"><caption>{spec.title ?? 'Chart data'}</caption><thead><tr><th>Series</th><th>{spec.xLabel ?? 'x'}</th><th>{spec.yLabel ?? 'y'}</th></tr></thead><tbody>{spec.points.flatMap((s, si) => s.points.map((p, i) => <tr key={`${si}-${i}`}><td>{s.name}</td><td>{p[0]}</td><td>{p[1]}</td></tr>))}</tbody></table>;
  return <table className="tv-sr"><caption>{spec.title ?? 'Chart data'}</caption><thead><tr><th>{spec.xLabel ?? 'Label'}</th>{spec.series.map((s, i) => <th key={i}>{s.name}</th>)}</tr></thead>
    <tbody>{spec.labels.map((l, i) => <tr key={i}><td>{l}</td>{spec.series.map((s, si) => <td key={si}>{s.values[i] == null ? '' : formatValue(s.values[i] as number, spec.unit)}</td>)}</tr>)}</tbody></table>;
}
