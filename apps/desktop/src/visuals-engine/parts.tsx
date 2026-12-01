import type { CSSProperties, ReactNode } from 'react';
import type { VisualTheme } from './theme';

/** A hover card. x/y are in SVG pixels (the SVG is drawn 1:1 with its box). */
export type TipRow = { color?: string; label: string; value: string; strong?: boolean };
/** beside: half the width of the hovered band; the card then sits beside it instead of over it. */
export type Tip = { x: number; y: number; title: string; rows: TipRow[]; note?: string; beside?: number };

export type ChartProps<S> = {
  spec: S;
  theme: VisualTheme;
  width: number;
  /** Series hidden from the legend. Colors never shift when one is hidden: color follows the series. */
  hidden: ReadonlySet<string>;
  /** Play the one entrance. False for reduced motion, exports and redraws. */
  animate: boolean;
  onTip: (tip: Tip | null) => void;
};

/** Arrow / Home / End navigation over n items. Returns the next index, or null for other keys. */
export function stepKey(key: string, cur: number | null, n: number, back = 'ArrowLeft', fwd = 'ArrowRight'): number | null {
  if (n <= 0) return null;
  if (key === 'Home') return 0;
  if (key === 'End') return n - 1;
  if (key === fwd) return Math.min(n - 1, (cur ?? -1) + 1);
  if (key === back) return Math.max(0, (cur ?? n) - 1);
  return null;
}

/** Entrance stagger: 40 ms per item, the whole entrance capped near 900 ms. */
export function delay(i: number, count: number, step = 40, cap = 360): CSSProperties {
  // Many items share the cap evenly so the last one still starts by `cap` ms.
  const each = count > 1 ? Math.min(step, cap / (count - 1)) : 0;
  return { animationDelay: `${Math.round(i * each)}ms` };
}

/** Axis value labels on the left, recessive hairline grid. */
export function YGrid({ ticks, y, left, right, label, theme }: { ticks: number[]; y: (v: number) => number; left: number; right: number; label: (v: number) => string; theme: VisualTheme }) {
  return <g className="tve-grid" aria-hidden="true">
    {ticks.map(v => <g key={v}>
      <line x1={left} x2={right} y1={y(v)} y2={y(v)} stroke={v === 0 ? theme.axis : theme.grid} strokeWidth={1} shapeRendering="crispEdges"/>
      <text x={left - 8} y={y(v) + 4} textAnchor="end" fontSize={11} fill={theme.muted} style={{ fontVariantNumeric: 'tabular-nums' }}>{label(v)}</text>
    </g>)}
  </g>;
}

export function Svg({ width, height, label, theme, children, onLeave, onKeyDown, focusable = false, style }: { width: number; height: number; label: string; theme: VisualTheme; children: ReactNode; onLeave?: () => void; onKeyDown?: (e: React.KeyboardEvent) => void; focusable?: boolean; style?: CSSProperties }) {
  return <svg className="tve-svg" xmlns="http://www.w3.org/2000/svg" width={width} height={height} viewBox={`0 0 ${width} ${height}`} role="img" aria-label={label}
    fontFamily={theme.font} fill={theme.ink} style={{ fontVariantNumeric: 'tabular-nums', ...style }}
    tabIndex={focusable ? 0 : undefined} onMouseLeave={onLeave} onBlur={onLeave} onKeyDown={onKeyDown}>
    {children}
  </svg>;
}

/** Rounded data end, square at the baseline (4 px radius, capped by the bar size). */
export function barPath(x: number, y: number, w: number, h: number, dir: 'up' | 'down' | 'right' | 'left', r = 4): string {
  if (w <= 0 || h <= 0) return '';
  const rr = Math.max(0, Math.min(r, w / 2, h / 2));
  const f = (n: number) => Math.round(n * 100) / 100;
  switch (dir) {
    case 'up': return `M${f(x)} ${f(y + h)}V${f(y + rr)}Q${f(x)} ${f(y)} ${f(x + rr)} ${f(y)}H${f(x + w - rr)}Q${f(x + w)} ${f(y)} ${f(x + w)} ${f(y + rr)}V${f(y + h)}Z`;
    case 'down': return `M${f(x)} ${f(y)}V${f(y + h - rr)}Q${f(x)} ${f(y + h)} ${f(x + rr)} ${f(y + h)}H${f(x + w - rr)}Q${f(x + w)} ${f(y + h)} ${f(x + w)} ${f(y + h - rr)}V${f(y)}Z`;
    case 'right': return `M${f(x)} ${f(y)}H${f(x + w - rr)}Q${f(x + w)} ${f(y)} ${f(x + w)} ${f(y + rr)}V${f(y + h - rr)}Q${f(x + w)} ${f(y + h)} ${f(x + w - rr)} ${f(y + h)}H${f(x)}Z`;
    case 'left': return `M${f(x + w)} ${f(y)}H${f(x + rr)}Q${f(x)} ${f(y)} ${f(x)} ${f(y + rr)}V${f(y + h - rr)}Q${f(x)} ${f(y + h)} ${f(x + rr)} ${f(y + h)}H${f(x + w)}Z`;
  }
}

/** Smooth line through points (monotone cubic, so it never overshoots the data). */
export function monotonePath(pts: { x: number; y: number }[]): string {
  const f = (n: number) => Math.round(n * 100) / 100;
  if (pts.length === 0) return '';
  if (pts.length === 1) return `M${f(pts[0].x)} ${f(pts[0].y)}`;
  if (pts.length === 2) return `M${f(pts[0].x)} ${f(pts[0].y)}L${f(pts[1].x)} ${f(pts[1].y)}`;
  const n = pts.length, dx: number[] = [], m: number[] = [], t: number[] = [];
  for (let i = 0; i < n - 1; i++) { dx[i] = pts[i + 1].x - pts[i].x; m[i] = dx[i] ? (pts[i + 1].y - pts[i].y) / dx[i] : 0; }
  t[0] = m[0]; t[n - 1] = m[n - 2];
  for (let i = 1; i < n - 1; i++) t[i] = m[i - 1] * m[i] <= 0 ? 0 : 3 * (dx[i - 1] + dx[i]) / ((2 * dx[i] + dx[i - 1]) / m[i - 1] + (dx[i] + 2 * dx[i - 1]) / m[i]);
  let d = `M${f(pts[0].x)} ${f(pts[0].y)}`;
  for (let i = 0; i < n - 1; i++) {
    const h = dx[i] / 3;
    d += `C${f(pts[i].x + h)} ${f(pts[i].y + h * t[i])} ${f(pts[i + 1].x - h)} ${f(pts[i + 1].y - h * t[i + 1])} ${f(pts[i + 1].x)} ${f(pts[i + 1].y)}`;
  }
  return d;
}
