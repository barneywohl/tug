import { useMemo, useState } from 'react';
import { extent, fit, formatValue, niceTicks, textWidth } from './format';
import { barPath, delay, monotonePath, stepKey, Svg, YGrid, type ChartProps, type TipRow } from './parts';
import type { CartesianSpec } from './spec';
import { seriesColor } from './theme';

/** Bar (vertical, horizontal, grouped, stacked), line and area. One shared hover: the whole category. */
export function Cartesian(props: ChartProps<CartesianSpec>) {
  return props.spec.kind === 'bar' && props.spec.horizontal ? <HBars {...props}/> : <VChart {...props}/>;
}

function useVisible(spec: CartesianSpec, hidden: ReadonlySet<string>) {
  return useMemo(() => spec.series.map((s, i) => ({ ...s, color: i, on: !hidden.has(s.name) })), [spec, hidden]);
}

function tipRows(spec: CartesianSpec, idx: number, series: ReturnType<typeof useVisible>, theme: ChartProps<CartesianSpec>['theme']): TipRow[] {
  const rows = series.filter(s => s.on).map(s => ({ color: seriesColor(theme, s.color), label: s.name, value: formatValue(s.values[idx], spec.unit), v: s.values[idx] ?? -Infinity }));
  // Many series: biggest first, so the tooltip reads like a ranking at that point.
  if (rows.length > 3) rows.sort((a, b) => b.v - a.v);
  const out: TipRow[] = rows.map(({ v: _v, ...r }) => r);
  if (spec.stacked && rows.length > 1) {
    // A total with a missing part is not a total: say how many are missing instead of adding zero.
    const vis = series.filter(s => s.on);
    const missing = vis.filter(s => s.values[idx] == null).length;
    const total = vis.reduce((a, s) => a + (s.values[idx] ?? 0), 0);
    out.push(missing ? { label: `Total (${missing} missing)`, value: 'Not complete', strong: true } : { label: 'Total', value: formatValue(total, spec.unit), strong: true });
  }
  return out;
}

function VChart({ spec, theme, width, hidden, animate, onTip }: ChartProps<CartesianSpec>) {
  const [active, setActive] = useState<number | null>(null);
  const series = useVisible(spec, hidden);
  const on = series.filter(s => s.on);
  const n = spec.labels.length;
  const narrow = width < 520;
  const height = narrow ? 220 : 268;
  const isBar = spec.kind === 'bar';
  const stacked = spec.stacked && (isBar || spec.kind === 'area');

  // Domain: stacked sums, or every visible value. Bars and areas include zero.
  const vals: number[] = [];
  if (stacked) for (let i = 0; i < n; i++) vals.push(on.reduce((a, s) => a + Math.max(0, s.values[i] ?? 0), 0));
  else for (const s of on) for (const v of s.values) if (v != null) vals.push(v);
  const [lo0, hi0] = extent(vals.length ? vals : [0, 1], spec.kind !== 'line');
  const ticks = niceTicks(lo0, hi0, narrow ? 4 : 5);
  const lo = ticks[0], hi = ticks[ticks.length - 1];
  const tickLabel = (v: number) => formatValue(v, spec.unit && spec.unit.length <= 4 ? spec.unit : undefined, true);
  const left = 10 + Math.min(80, Math.max(...ticks.map(t => textWidth(tickLabel(t), 11)))) + 10;

  // Direct end labels for a few lines: reserve room on the right.
  const endLabels = !isBar && on.length >= 2 && on.length <= 4 && !narrow;
  const endW = endLabels ? Math.min(120, Math.max(...on.map(s => textWidth(s.name, 11))) + 18) : 0;
  const right = width - 12 - endW;
  const top = 14, bottom = height - 30;
  const y = (v: number) => bottom - (v - lo) / (hi - lo || 1) * (bottom - top);
  const band = (right - left) / Math.max(1, n);
  const x = (i: number) => isBar ? left + band * (i + 0.5) : n === 1 ? (left + right) / 2 : left + 6 + i / (n - 1) * (right - left - 12);

  // X labels: thin to what fits; keep the first and last.
  const avg = Math.max(...spec.labels.map(l => Math.min(textWidth(l, 11), 90))) + 12;
  const every = Math.max(1, Math.ceil(avg / Math.max(1, (right - left) / n)));
  const showLabel = (i: number) => i % every === 0 || (i === n - 1 && (n - 1) % every > every / 2);

  const show = (i: number | null) => {
    setActive(i);
    if (i == null) return onTip(null);
    onTip({ x: x(i), y: top, title: spec.labels[i], rows: tipRows(spec, i, series, theme), beside: isBar ? band / 2 : 10 });
  };
  const onKey = (e: React.KeyboardEvent) => { const next = stepKey(e.key, active, n); if (next != null) { e.preventDefault(); show(next); } };

  const marks: JSX.Element[] = [];
  if (isBar) {
    const groups = stacked ? 1 : Math.max(1, on.length);
    const groupW = Math.min(band * 0.72, groups * 28 + (groups - 1) * 2);
    const bw = Math.max(2, (groupW - (groups - 1) * 2) / groups);
    const valueLabels = on.length === 1 && n <= 14 && bw >= 18;
    for (let i = 0; i < n; i++) {
      let acc = 0;
      on.forEach((s, gi) => {
        const v = s.values[i];
        // A zero draws nothing (the hover card still says 0); null is a gap.
        if (v == null || v === 0) return;
        const color = seriesColor(theme, s.color);
        let x0: number, y0: number, h: number, neg = v < 0;
        if (stacked) {
          const base = acc; acc += Math.max(0, v);
          x0 = x(i) - bw / 2; y0 = y(acc); h = Math.max(0, y(base) - y(acc) - (gi > 0 ? 2 : 0));
          neg = false;
        } else {
          x0 = x(i) - groupW / 2 + gi * (bw + 2); y0 = neg ? y(0) : y(v); h = Math.abs(y(v) - y(0));
        }
        const topOfStack = !stacked || gi === on.length - 1 || on.slice(gi + 1).every(o => (o.values[i] ?? 0) <= 0);
        const d = topOfStack ? barPath(x0, y0, bw, Math.max(1, h), neg ? 'down' : 'up') : `M${x0} ${y0}h${bw}v${h}h${-bw}Z`;
        marks.push(<path key={`b${gi}-${i}`} d={d} fill={color} className={`tve-bar${neg ? ' tve-neg' : ''}`} style={animate ? delay(i, n) : undefined}
          opacity={active != null && active !== i ? 0.5 : 1}/>);
        if (valueLabels) marks.push(<text key={`v${i}`} x={x0 + bw / 2} y={neg ? y0 + h + 14 : y0 - 6} textAnchor="middle" fontSize={11} fontWeight={600} fill={theme.ink2} className="tve-fade" style={animate ? { animationDelay: '520ms' } : undefined}>{formatValue(v, spec.unit, true)}</text>);
      });
    }
  } else {
    // Area fills first (under lines), then lines, then end markers.
    const base: number[] = Array(n).fill(0);
    const paths = on.map(s => {
      const color = seriesColor(theme, s.color);
      const segs: { x: number; y: number; y0: number; i: number }[][] = [];
      let seg: typeof segs[number] = [];
      s.values.forEach((v, i) => {
        if (v == null || (stacked && Number.isNaN(base[i]))) { if (seg.length) segs.push(seg); seg = []; return; }
        const b = stacked ? base[i] : 0;
        seg.push({ x: x(i), y: y(b + v), y0: y(b), i });
      });
      if (seg.length) segs.push(seg);
      // A missing value poisons the base above it (NaN), so upper series break there instead of dipping.
      if (stacked) s.values.forEach((v, i) => { base[i] = v == null ? NaN : base[i] + Math.max(0, v); });
      return { s, color, segs };
    });
    paths.forEach(({ s, color, segs }) => segs.forEach((sg, k) => {
      if (spec.kind === 'area') {
        const upper = monotonePath(sg);
        const lower = monotonePath([...sg].reverse().map(p => ({ x: p.x, y: p.y0 }))).replace(/^M/, 'L');
        marks.push(<path key={`a${s.name}${k}`} d={`${upper}${lower}Z`} fill={color} fillOpacity={stacked ? 0.28 : 0.12} className="tve-fade" style={animate ? { animationDelay: '200ms' } : undefined}/>);
      }
    }));
    paths.forEach(({ s, color, segs }) => segs.forEach((sg, k) => {
      marks.push(<path key={`l${s.name}${k}`} d={monotonePath(sg)} fill="none" stroke={color} strokeWidth={2} strokeLinejoin="round" strokeLinecap="round" pathLength={1} className="tve-draw" style={animate ? delay(on.indexOf(s), on.length, 120) : undefined}/>);
      if (sg.length === 1) marks.push(<circle key={`p${s.name}${k}`} cx={sg[0].x} cy={sg[0].y} r={4} fill={color} stroke={theme.bg} strokeWidth={2}/>);
    }));
    // End dot on each line: where the story lands.
    paths.forEach(({ s, color, segs }) => {
      const last = segs[segs.length - 1]?.[segs[segs.length - 1].length - 1];
      if (last && n > 1) marks.push(<circle key={`e${s.name}`} cx={last.x} cy={last.y} r={4} fill={color} stroke={theme.bg} strokeWidth={2} className="tve-pop" style={animate ? { animationDelay: '700ms' } : undefined}/>);
    });
    if (endLabels) {
      const ends = paths.map(({ s, color, segs }) => { const l = segs[segs.length - 1]?.[segs[segs.length - 1].length - 1]; return l ? { name: s.name, color, px: l.x, py: l.y, ly: l.y } : null; }).filter(Boolean) as { name: string; color: string; px: number; py: number; ly: number }[];
      ends.sort((a, b) => a.py - b.py);
      for (let i = 1; i < ends.length; i++) if (ends[i].ly - ends[i - 1].ly < 14) ends[i].ly = ends[i - 1].ly + 14;
      ends.forEach(e => {
        const lx = right + 10;
        if (Math.abs(e.ly - e.py) > 3) marks.push(<path key={`ll${e.name}`} d={`M${e.px + 5} ${e.py}L${lx - 3} ${e.ly}`} stroke={theme.axis} strokeWidth={1} fill="none"/>);
        marks.push(<text key={`lt${e.name}`} x={lx} y={e.ly + 4} fontSize={11} fill={theme.ink2} className="tve-fade" style={animate ? { animationDelay: '760ms' } : undefined}>{fit(e.name, endW - 10, 11)}</text>);
      });
    }
    if (active != null) on.forEach(s => {
      const v = s.values[active];
      if (v == null || (stacked && on.slice(0, on.indexOf(s)).some(o => o.values[active] == null))) return;
      const b = stacked ? on.slice(0, on.indexOf(s)).reduce((a, o) => a + Math.max(0, o.values[active] ?? 0), 0) : 0;
      marks.push(<circle key={`h${s.name}`} cx={x(active)} cy={y(b + v)} r={5} fill={seriesColor(theme, s.color)} stroke={theme.bg} strokeWidth={2} pointerEvents="none"/>);
    });
  }

  return <Svg width={width} height={height} theme={theme} label={spec.title ?? 'Chart'} focusable onLeave={() => show(null)} onKeyDown={onKey}>
    <YGrid ticks={ticks} y={y} left={left} right={right} label={tickLabel} theme={theme}/>
    {active != null && (isBar
      ? <rect x={x(active) - band / 2} y={top} width={band} height={bottom - top} fill={theme.surface} rx={6} pointerEvents="none"/>
      : <line x1={x(active)} x2={x(active)} y1={top} y2={bottom} stroke={theme.axis} strokeWidth={1} pointerEvents="none"/>)}
    <g aria-hidden="true">
      {spec.labels.map((l, i) => showLabel(i) ? <text key={i} x={x(i)} y={bottom + 18} fontSize={11} fill={active === i ? theme.ink : theme.muted} textAnchor={!isBar && i === 0 && n > 1 ? 'start' : !isBar && i === n - 1 && n > 1 ? 'end' : 'middle'}>{fit(l, Math.max(28, band * every - 6), 11)}</text> : null)}
    </g>
    <g aria-hidden="true">{marks}</g>
    {spec.yLabel && !narrow && <text x={left} y={top - 4} fontSize={10} fill={theme.muted} aria-hidden="true">{spec.yLabel}</text>}
    <g className="tve-hit">
      {spec.labels.map((_, i) => <rect key={i} x={isBar ? x(i) - band / 2 : x(i) - (right - left) / Math.max(1, n - 1) / 2} y={top} width={isBar ? band : (right - left) / Math.max(1, n - 1)} height={bottom - top + 24} fill="transparent" onMouseEnter={() => show(i)} onMouseMove={() => active !== i && show(i)}/>)}
    </g>
  </Svg>;
}

function HBars({ spec, theme, width, hidden, animate, onTip }: ChartProps<CartesianSpec>) {
  const [active, setActive] = useState<number | null>(null);
  const series = useVisible(spec, hidden);
  const on = series.filter(s => s.on);
  const n = spec.labels.length;
  const groups = spec.stacked ? 1 : Math.max(1, on.length);
  const barH = groups === 1 ? 20 : Math.max(8, Math.min(14, 30 / groups));
  const rowH = groups * barH + (groups - 1) * 2 + 14;
  const labelW = Math.min(width * 0.36, Math.max(...spec.labels.map(l => textWidth(l, 12))) + 8);
  const vals: number[] = [];
  if (spec.stacked) for (let i = 0; i < n; i++) vals.push(on.reduce((a, s) => a + Math.max(0, s.values[i] ?? 0), 0));
  else for (const s of on) for (const v of s.values) if (v != null) vals.push(v);
  const [lo0, hi0] = extent(vals.length ? vals : [0, 1], true);
  const ticks = niceTicks(lo0, hi0, width < 520 ? 3 : 5);
  const lo = ticks[0], hi = ticks[ticks.length - 1];
  const valueW = 56;
  const left = 12 + labelW + 8, right = width - 12 - valueW, top = 6;
  const height = top + n * rowH + 22;
  const x = (v: number) => left + (v - lo) / (hi - lo || 1) * (right - left);
  const show = (i: number | null) => { setActive(i); onTip(i == null ? null : { x: (left + right) / 2, y: top + i * rowH, title: spec.labels[i], rows: tipRows(spec, i, series, theme) }); };
  const onKey = (e: React.KeyboardEvent) => { const next = stepKey(e.key, active, n, 'ArrowUp', 'ArrowDown'); if (next != null) { e.preventDefault(); show(next); } };
  return <Svg width={width} height={height} theme={theme} label={spec.title ?? 'Bar chart'} focusable onLeave={() => show(null)} onKeyDown={onKey}>
    <g aria-hidden="true">
      {ticks.map(t => <g key={t}><line x1={x(t)} x2={x(t)} y1={top} y2={height - 20} stroke={t === 0 ? theme.axis : theme.grid} shapeRendering="crispEdges"/>
        <text x={x(t)} y={height - 6} fontSize={11} fill={theme.muted} textAnchor="middle">{formatValue(t, spec.unit && spec.unit.length <= 4 ? spec.unit : undefined, true)}</text></g>)}
    </g>
    {active != null && <rect x={4} y={top + active * rowH} width={width - 8} height={rowH} rx={6} fill={theme.surface}/>}
    <g aria-hidden="true">
      {spec.labels.map((l, i) => {
        const cy = top + i * rowH + 7;
        let acc = 0;
        const total = on.reduce((a, s) => a + (s.values[i] ?? 0), 0);
        const complete = on.every(s => s.values[i] != null);
        return <g key={i} opacity={active != null && active !== i ? 0.5 : 1}>
          <text x={12 + labelW} y={cy + (groups * barH + (groups - 1) * 2) / 2 + 4} fontSize={12} fill={theme.ink2} textAnchor="end">{fit(l, labelW, 12)}</text>
          {on.map((s, gi) => {
            const v = s.values[i];
            if (v == null) return null;
            const color = seriesColor(theme, s.color);
            if (spec.stacked) { const b = acc; acc += Math.max(0, v); return <path key={gi} d={gi === on.length - 1 ? barPath(x(b), cy, Math.max(1, x(acc) - x(b)), barH, 'right') : `M${x(b)} ${cy}h${Math.max(0, x(acc) - x(b) - 2)}v${barH}h${-Math.max(0, x(acc) - x(b) - 2)}Z`} fill={color} className="tve-barx" style={animate ? delay(i, n) : undefined}/>; }
            const by = cy + gi * (barH + 2), neg = v < 0;
            return <g key={gi}>
              <path d={barPath(neg ? x(v) : x(0), by, Math.max(1, Math.abs(x(v) - x(0))), barH, neg ? 'left' : 'right')} fill={color} className={`tve-barx${neg ? ' tve-neg' : ''}`} style={animate ? delay(i, n) : undefined}/>
              {(on.length === 1 || barH >= 12) && <text x={(neg ? x(0) : x(v)) + 6} y={by + barH / 2 + 4} fontSize={11} fontWeight={600} fill={theme.ink2} className="tve-fade" style={animate ? { animationDelay: '520ms' } : undefined}>{formatValue(v, spec.unit, true)}</text>}
            </g>;
          })}
          {spec.stacked && on.length > 1 && complete && <text x={x(acc) + 6} y={cy + barH / 2 + 4} fontSize={11} fontWeight={600} fill={theme.ink2}>{formatValue(total, spec.unit, true)}</text>}
        </g>;
      })}
    </g>
    <g className="tve-hit">{spec.labels.map((_, i) => <rect key={i} x={0} y={top + i * rowH} width={width} height={rowH} fill="transparent" onMouseEnter={() => show(i)}/>)}</g>
  </Svg>;
}
