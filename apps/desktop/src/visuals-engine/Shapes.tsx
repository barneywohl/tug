/** Pie and donut, scatter, heatmap and map lite. */
import { useId, useMemo, useState } from 'react';
import { extent, fit, formatValue, niceTicks, textWidth } from './format';
import { delay, stepKey, Svg, YGrid, type ChartProps } from './parts';
import type { HeatmapSpec, MapSpec, PieSpec, ScatterSpec } from './spec';
import { inkOn, seqColor, seriesColor } from './theme';
import { US_TILES } from './us-tiles';

const f = (n: number) => Math.round(n * 100) / 100;

/** Pie or donut. Past 7 slices the smallest fold into "Other" (named in the legend and the table). */
export function Radial({ spec, theme, width, hidden, animate, onTip }: ChartProps<PieSpec>) {
  const [active, setActive] = useState<number | null>(null);
  const slices = useMemo(() => {
    const all = spec.labels.map((label, i) => ({ label, value: spec.values[i] ?? 0, i, other: false })).filter(s => s.value > 0 && !hidden.has(s.label));
    if (all.length <= 7) return all;
    const sorted = [...all].sort((a, b) => b.value - a.value);
    const keep = sorted.slice(0, 6), rest = sorted.slice(6);
    // "Other" is a sum of the model's own values, named with its count; the table lists every part.
    return [...keep.sort((a, b) => a.i - b.i), { label: `Other (${rest.length})`, value: rest.reduce((a, s) => a + s.value, 0), i: 7, other: true }];
  }, [spec, hidden]);
  const total = slices.reduce((a, s) => a + s.value, 0);
  const narrow = width < 520;
  const size = narrow ? Math.min(width - 32, 220) : 240;
  const height = size + 16;
  const cx = narrow ? width / 2 : Math.min(width / 2, size / 2 + 24), cy = height / 2, r = size / 2 - 4;
  const inner = spec.kind === 'donut' ? r * 0.62 : 0;
  let a0 = -Math.PI / 2;
  const arcs = slices.map((s, k) => {
    const da = total ? s.value / total * Math.PI * 2 : 0;
    const a1 = a0 + da, mid = a0 + da / 2;
    const gap = slices.length > 1 ? Math.min(0.012 * 2, da / 4) : 0; // surface gap between slices
    const p = (rad: number, a: number) => `${f(cx + rad * Math.cos(a))} ${f(cy + rad * Math.sin(a))}`;
    const s0 = a0 + gap / 2, s1 = a1 - gap / 2, large = s1 - s0 > Math.PI ? 1 : 0;
    const full = slices.length === 1;
    const d = full
      ? inner ? `M${p(r, 0)}A${r} ${r} 0 1 1 ${p(r, Math.PI)}A${r} ${r} 0 1 1 ${p(r, 0)}M${p(inner, 0)}A${inner} ${inner} 0 1 0 ${p(inner, Math.PI)}A${inner} ${inner} 0 1 0 ${p(inner, 0)}Z` : `M${p(r, 0)}A${r} ${r} 0 1 1 ${p(r, Math.PI)}A${r} ${r} 0 1 1 ${p(r, 0)}Z`
      : inner ? `M${p(r, s0)}A${r} ${r} 0 ${large} 1 ${p(r, s1)}L${p(inner, s1)}A${inner} ${inner} 0 ${large} 0 ${p(inner, s0)}Z` : `M${f(cx)} ${f(cy)}L${p(r, s0)}A${r} ${r} 0 ${large} 1 ${p(r, s1)}Z`;
    a0 = a1;
    // Colors follow display order after folding, so no two slices share one; Other is neutral.
    return { ...s, d, mid, share: total ? s.value / total : 0, color: s.other ? theme.muted : seriesColor(theme, k), k };
  });
  const show = (k: number | null) => {
    setActive(k);
    if (k == null) return onTip(null);
    const a = arcs[k];
    onTip({ x: cx + r * 0.8 * Math.cos(a.mid), y: cy + r * 0.8 * Math.sin(a.mid), title: a.label, rows: [{ color: a.color, label: 'Value', value: formatValue(a.value, spec.unit) }, { label: 'Share', value: `${(a.share * 100).toFixed(a.share < 0.1 ? 1 : 0)}%` }] });
  };
  const focus = active != null ? arcs[active] : null;
  const legendX = cx + r + 32;
  return <Svg width={width} height={narrow ? height + arcs.length * 22 + 8 : Math.max(height, arcs.length * 26 + 20)} theme={theme} label={spec.title ?? 'Pie chart'} focusable onLeave={() => show(null)}
    onKeyDown={e => { const next = stepKey(e.key, active, arcs.length); if (next != null) { e.preventDefault(); show(next); } }}>
    <g className={animate ? 'tve-spin' : undefined} style={{ transformOrigin: `${cx}px ${cy}px` }}>
      {arcs.map(a => <path key={a.k} d={a.d} fill={a.color} fillRule="evenodd" className="tve-fade" style={animate ? delay(a.k, arcs.length, 70) : undefined}
        opacity={active != null && active !== a.k ? 0.4 : 1}
        transform={active === a.k ? `translate(${f(4 * Math.cos(a.mid))} ${f(4 * Math.sin(a.mid))})` : undefined}
        onMouseEnter={() => show(a.k)}/>)}
    </g>
    {inner > 0 && <g pointerEvents="none">
      <text x={cx} y={cy + 2} textAnchor="middle" fontFamily={theme.display} fontSize={Math.min(30, inner * 0.5)} fontWeight={600} fill={theme.ink}>{focus ? `${(focus.share * 100).toFixed(focus.share < 0.1 ? 1 : 0)}%` : formatValue(total, spec.unit, true)}</text>
      <text x={cx} y={cy + 22} textAnchor="middle" fontSize={11} fill={theme.muted}>{focus ? fit(focus.label, inner * 1.6, 11) : 'Total'}</text>
    </g>}
    <g>
      {arcs.map((a, k) => {
        const lx = narrow ? 16 : legendX, ly = narrow ? height + 14 + k * 22 : cy - arcs.length * 13 + k * 26 + 8;
        const avail = (narrow ? width - 32 : width - legendX - 12) - 90;
        return <g key={k} opacity={active != null && active !== k ? 0.5 : 1} onMouseEnter={() => show(k)}>
          <rect x={lx} y={ly - 9} width={10} height={10} rx={3} fill={a.color}/>
          <text x={lx + 18} y={ly} fontSize={12} fill={theme.ink2}>{fit(a.label, Math.max(40, avail), 12)}</text>
          <text x={narrow ? width - 16 : Math.min(width - 12, legendX + 18 + Math.max(40, avail) + 84)} y={ly} fontSize={12} fontWeight={600} fill={theme.ink} textAnchor="end">{`${(a.share * 100).toFixed(a.share < 0.1 ? 1 : 0)}%`}</text>
        </g>;
      })}
    </g>
  </Svg>;
}

/** Scatter: nearest point within 28 px wins the hover. Size encodes a third number when given. */
export function Scatter({ spec, theme, width, hidden, animate, onTip }: ChartProps<ScatterSpec>) {
  const [active, setActive] = useState<number | null>(null);
  const names = useMemo(() => [...new Set(spec.points.map(p => p.series))], [spec]);
  const pts = spec.points.filter(p => !hidden.has(p.series));
  const narrow = width < 520, height = narrow ? 240 : 300;
  const yt = niceTicks(...extent(pts.map(p => p.y), false), narrow ? 4 : 5);
  const xt = niceTicks(...extent(pts.map(p => p.x), false), narrow ? 4 : 6);
  const yl = (v: number) => formatValue(v, spec.unit && spec.unit.length <= 4 ? spec.unit : undefined, true);
  const left = 10 + Math.min(80, Math.max(...yt.map(t => textWidth(yl(t), 11)))) + 10, right = width - 16, top = 14, bottom = height - (spec.xLabel ? 44 : 30);
  const X = (v: number) => left + (v - xt[0]) / (xt[xt.length - 1] - xt[0] || 1) * (right - left);
  const Y = (v: number) => bottom - (v - yt[0]) / (yt[yt.length - 1] - yt[0] || 1) * (bottom - top);
  const sizes = pts.map(p => p.size).filter((s): s is number => s != null);
  const smax = sizes.length ? Math.max(...sizes) : 0;
  const R = (p: typeof pts[number]) => p.size != null && smax > 0 ? 4 + Math.sqrt(p.size / smax) * 14 : 5;
  const many = pts.length > 80;
  const show = (i: number | null) => {
    setActive(i);
    if (i == null) return onTip(null);
    const p = pts[i];
    onTip({ x: X(p.x), y: Y(p.y) - R(p), title: p.label ?? p.series, rows: [
      ...(names.length > 1 || p.label ? [{ color: seriesColor(theme, names.indexOf(p.series)), label: 'Group', value: p.series }] : []),
      { label: spec.xLabel ?? 'x', value: formatValue(p.x, spec.xUnit) }, { label: spec.yLabel ?? 'y', value: formatValue(p.y, spec.unit) },
      ...(p.size != null ? [{ label: 'Size', value: formatValue(p.size) }] : []),
    ] });
  };
  const move = (e: React.MouseEvent<SVGRectElement>) => {
    const box = (e.currentTarget.ownerSVGElement ?? e.currentTarget).getBoundingClientRect();
    const mx = (e.clientX - box.left) * (width / (box.width || width)), my = (e.clientY - box.top) * (height / (box.height || height));
    let best = -1, bd = 28 * 28;
    pts.forEach((p, i) => { const d = (X(p.x) - mx) ** 2 + (Y(p.y) - my) ** 2; if (d < bd) { bd = d; best = i; } });
    if ((best < 0 ? null : best) !== active) show(best < 0 ? null : best);
  };
  return <Svg width={width} height={height} theme={theme} label={spec.title ?? 'Scatter plot'} focusable onLeave={() => show(null)}
    onKeyDown={e => { const next = stepKey(e.key, active, pts.length); if (next != null) { e.preventDefault(); show(next); } }}>
    <YGrid ticks={yt} y={Y} left={left} right={right} label={yl} theme={theme}/>
    <g aria-hidden="true">{xt.map(t => <text key={t} x={X(t)} y={bottom + 18} fontSize={11} fill={theme.muted} textAnchor="middle">{formatValue(t, spec.xUnit, true)}</text>)}</g>
    {spec.xLabel && <text x={(left + right) / 2} y={height - 6} fontSize={11} fill={theme.muted} textAnchor="middle" aria-hidden="true">{spec.xLabel}</text>}
    {spec.yLabel && !narrow && <text x={left} y={top - 4} fontSize={10} fill={theme.muted} aria-hidden="true">{spec.yLabel}</text>}
    <g aria-hidden="true">
      {pts.map((p, i) => <circle key={i} cx={X(p.x)} cy={Y(p.y)} r={R(p)} fill={seriesColor(theme, names.indexOf(p.series))} fillOpacity={many || p.size != null ? 0.6 : 0.88}
        stroke={theme.bg} strokeWidth={many ? 1 : 2} className="tve-pop" style={animate ? delay(i, pts.length, 12, 420) : undefined}
        opacity={active != null && active !== i ? 0.5 : 1}/>)}
      {active != null && <circle cx={X(pts[active].x)} cy={Y(pts[active].y)} r={R(pts[active]) + 3} fill="none" stroke={theme.ink} strokeWidth={1.5}/>}
      {!many && pts.map((p, i) => p.label && pts.length <= 14 ? <text key={`t${i}`} x={X(p.x) + R(p) + 4} y={Y(p.y) + 4} fontSize={11} fill={theme.ink2} className="tve-fade" style={animate ? { animationDelay: '500ms' } : undefined}>{fit(p.label, 110, 11)}</text> : null)}
    </g>
    <rect className="tve-hit" x={left} y={top} width={right - left} height={bottom - top} fill="transparent" onMouseMove={move}/>
  </Svg>;
}

/** Heatmap: one teal ramp, light (low) to strong (high); value printed in a cell when it fits. */
export function Heatmap({ spec, theme, width, animate, onTip }: ChartProps<HeatmapSpec>) {
  const [active, setActive] = useState<[number, number] | null>(null);
  const flat = spec.values.flat().filter((v): v is number => v != null);
  const lo = Math.min(...flat), hi = Math.max(...flat);
  const labelW = Math.min(width * 0.3, Math.max(...spec.rows.map(r => textWidth(r, 12))) + 10);
  const left = 12 + labelW, right = width - 12, top = 26;
  const cw = (right - left) / spec.columns.length;
  const ch = Math.max(22, Math.min(40, cw * 0.8));
  const height = top + spec.rows.length * ch + 40;
  const every = Math.max(1, Math.ceil((Math.max(...spec.columns.map(c => textWidth(c, 11))) + 8) / cw));
  const show = (cell: [number, number] | null) => {
    setActive(cell);
    if (!cell) return onTip(null);
    const [r, c] = cell;
    onTip({ x: left + (c + 0.5) * cw, y: top + r * ch, title: `${spec.rows[r]}, ${spec.columns[c]}`, rows: [{ color: spec.values[r][c] != null ? seqColor(theme, spec.values[r][c]!, lo, hi) : undefined, label: 'Value', value: formatValue(spec.values[r][c], spec.unit) }] });
  };
  const legendW = Math.min(200, width - 24);
  const gid = `tve-seq-${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const R = spec.rows.length, C = spec.columns.length;
  const onKey = (e: React.KeyboardEvent) => {
    const [r, c] = active ?? [0, -1];
    const next: [number, number] | null = e.key === 'ArrowRight' ? [r, Math.min(C - 1, c + 1)] : e.key === 'ArrowLeft' ? [r, Math.max(0, c - 1)] : e.key === 'ArrowDown' ? [Math.min(R - 1, r + (active ? 1 : 0)), Math.max(0, c)] : e.key === 'ArrowUp' ? [Math.max(0, r - 1), Math.max(0, c)] : e.key === 'Home' ? [0, 0] : e.key === 'End' ? [R - 1, C - 1] : null;
    if (next) { e.preventDefault(); show(next); }
  };
  return <Svg width={width} height={height} theme={theme} label={spec.title ?? 'Heatmap'} focusable onLeave={() => show(null)} onKeyDown={onKey}>
    <g aria-hidden="true">
      {spec.columns.map((c, i) => i % every === 0 ? <text key={i} x={left + (i + 0.5) * cw} y={top - 9} fontSize={11} fill={active?.[1] === i ? theme.ink : theme.muted} textAnchor="middle">{fit(c, cw * every - 4, 11)}</text> : null)}
      {spec.rows.map((r, i) => <text key={i} x={left - 8} y={top + (i + 0.5) * ch + 4} fontSize={12} fill={active?.[0] === i ? theme.ink : theme.ink2} textAnchor="end">{fit(r, labelW - 4, 12)}</text>)}
      {spec.values.map((row, ri) => row.map((v, ci) => {
        const fill = v == null ? theme.surface : seqColor(theme, v, lo, hi);
        const txt = formatValue(v, undefined, true);
        return <g key={`${ri}-${ci}`} className="tve-fade" style={animate ? delay(ri + ci, spec.rows.length + spec.columns.length, 30, 420) : undefined}>
          <rect x={left + ci * cw + 1} y={top + ri * ch + 1} width={Math.max(0, cw - 2)} height={ch - 2} rx={4} fill={fill} stroke={active && active[0] === ri && active[1] === ci ? theme.ink : 'none'} strokeWidth={1.5}/>
          {v != null && textWidth(txt, 10.5) + 8 < cw && ch >= 22 && <text x={left + (ci + 0.5) * cw} y={top + (ri + 0.5) * ch + 4} fontSize={10.5} textAnchor="middle" fill={inkOn(fill)}>{txt}</text>}
        </g>;
      }))}
      <defs><linearGradient id={gid} x1="0" x2="1">{theme.seq.map((c, i) => <stop key={i} offset={i / (theme.seq.length - 1)} stopColor={c}/>)}</linearGradient></defs>
      <rect x={right - legendW} y={height - 26} width={legendW} height={8} rx={4} fill={`url(#${gid})`}/>
      <text x={right - legendW} y={height - 4} fontSize={10.5} fill={theme.muted}>{formatValue(lo, spec.unit, true)}</text>
      <text x={right} y={height - 4} fontSize={10.5} fill={theme.muted} textAnchor="end">{formatValue(hi, spec.unit, true)}</text>
    </g>
    <g className="tve-hit">{spec.rows.map((_, ri) => spec.columns.map((__, ci) => <rect key={`${ri}-${ci}`} x={left + ci * cw} y={top + ri * ch} width={cw} height={ch} fill="transparent" onMouseEnter={() => show([ri, ci])}/>))}</g>
  </Svg>;
}

/** Map lite: equal-area US state tiles on the sequential ramp. States with no value stay a quiet outline. */
export function MapLite({ spec, theme, width, animate, onTip }: ChartProps<MapSpec>) {
  const [active, setActive] = useState<string | null>(null);
  const byCode = new Map(spec.values.map(v => [v.code, v]));
  const nums = spec.values.map(v => v.value).filter((v): v is number => v != null);
  const lo = Math.min(...nums), hi = Math.max(...nums);
  const gap = 3, cols = 11, rows = 8;
  const cell = Math.min(52, (width - 24 - gap * (cols - 1)) / cols);
  const gw = cols * cell + (cols - 1) * gap, ox = (width - gw) / 2, oy = 6;
  const height = oy + rows * (cell + gap) + 34;
  const show = (code: string | null) => {
    setActive(code);
    if (!code) return onTip(null);
    const t = US_TILES.find(s => s[0] === code)!;
    const v = byCode.get(code);
    onTip({ x: ox + t[2] * (cell + gap) + cell / 2, y: oy + t[3] * (cell + gap), title: t[1], rows: [{ color: v?.value != null ? seqColor(theme, v.value, lo, hi) : undefined, label: 'Value', value: v ? formatValue(v.value, spec.unit) : 'Not given' }] });
  };
  const legendW = Math.min(200, width - 24);
  const gid = `tve-map-${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const order = US_TILES.filter(t => byCode.has(t[0])).sort((a, b) => a[3] - b[3] || a[2] - b[2]).map(t => t[0]);
  const onKey = (e: React.KeyboardEvent) => { const next = stepKey(e.key, active ? order.indexOf(active) : null, order.length); if (next != null) { e.preventDefault(); show(order[next]); } };
  return <Svg width={width} height={height} theme={theme} label={spec.title ?? 'Map'} focusable onLeave={() => show(null)} onKeyDown={onKey}>
    {US_TILES.map(([code, , c, r], i) => {
      const v = byCode.get(code)?.value;
      const fill = v != null ? seqColor(theme, v, lo, hi) : theme.bg;
      return <g key={code} className="tve-fade" style={animate ? delay(c + r, 18, 30, 420) : undefined} onMouseEnter={() => show(code)}>
        <rect x={ox + c * (cell + gap)} y={oy + r * (cell + gap)} width={cell} height={cell} rx={Math.min(6, cell / 6)} fill={fill} stroke={active === code ? theme.ink : v == null ? theme.axis : 'none'} strokeWidth={active === code ? 2 : 1} data-i={i}/>
        <text x={ox + c * (cell + gap) + cell / 2} y={oy + r * (cell + gap) + cell / 2 + 4} fontSize={Math.max(8, Math.min(12, cell / 3.4))} fontWeight={600} textAnchor="middle" fill={v != null ? inkOn(fill) : theme.muted} pointerEvents="none">{code}</text>
      </g>;
    })}
    <defs><linearGradient id={gid} x1="0" x2="1">{theme.seq.map((c, i) => <stop key={i} offset={i / (theme.seq.length - 1)} stopColor={c}/>)}</linearGradient></defs>
    <g aria-hidden="true">
      <rect x={width / 2 - legendW / 2} y={height - 26} width={legendW} height={8} rx={4} fill={`url(#${gid})`}/>
      <text x={width / 2 - legendW / 2} y={height - 4} fontSize={10.5} fill={theme.muted}>{formatValue(lo, spec.unit, true)}</text>
      <text x={width / 2 + legendW / 2} y={height - 4} fontSize={10.5} fill={theme.muted} textAnchor="end">{formatValue(hi, spec.unit, true)}</text>
    </g>
  </Svg>;
}
