/**
 * The chart card in a Tug reply: kind spine, title, takeaway, legend, the chart
 * with hover and keyboard inspect, and a quiet toolbar (View data, Copy image,
 * Save PNG, Save SVG, Show code, Open larger). The footer says where the numbers
 * came from and what Tug repaired. Nothing here changes a number.
 */
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { FocusedDialog } from '../a11y/FocusedDialog';
import { copyImage, copyText, standaloneSvg, svgToPng } from '../just-ask/visuals/export';
import { Icon, IconButton, type IconName } from '../just-ask/visuals/icons';
import { useThemeKey } from '../just-ask/visuals/theme';
import '../just-ask/visuals/visuals.css';
import { saveFile, saveMessage } from '../lib/save-file';
import { renderVizSvg } from '../viz/render';
import { Flow, KpiTiles, TableView, Timeline } from './Blocks';
import { Cartesian } from './Cartesian';
import { dataTable, describe, toCsv } from './describe';
import { formatValue } from './format';
import { normalizeVisual } from './normalize';
import type { Tip } from './parts';
import { repairVisual } from './repair';
import { Heatmap, MapLite, Radial, Scatter } from './Shapes';
import { KIND_NAMES, type Kind, type VisualSpec } from './spec';
import { seriesColor, THEMES, type ThemeName, type VisualTheme } from './theme';
import './visuals-engine.css';

const useIsoLayoutEffect = typeof window === 'undefined' ? useEffect : useLayoutEffect;

const KIND_ICON: Record<Kind, IconName> = { bar: 'chart', line: 'chart', area: 'chart', scatter: 'chart', pie: 'chart', donut: 'chart', heatmap: 'table', table: 'table', kpi: 'chart', timeline: 'plan', flow: 'diagram', map: 'chart' };

/** Sources whose entrance already played this session: switching back to a conversation does not replay it. */
const played = new Set<string>();
/** Short key for a source (djb2), so the set holds a few bytes per chart; capped at 500. */
const keyOf = (src: string) => { let h = 5381; for (let i = 0; i < src.length; i++) h = (h * 33 + src.charCodeAt(i)) | 0; return `${src.length}:${h}`; };
const markPlayed = (src: string) => { played.add(keyOf(src)); if (played.size > 500) played.delete(played.values().next().value as string); };

function prefersReducedMotion(): boolean {
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** Width of an element, following resizes. Starts from a sensible default so the first paint has a size. */
function useWidth(initial = 640): [React.RefObject<HTMLDivElement>, number] {
  const ref = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(initial);
  useIsoLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const read = () => { const cw = Math.floor(el.getBoundingClientRect().width); if (cw > 0) setW(cw); };
    read();
    if (typeof ResizeObserver !== 'function') return;
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

export type VisualCardProps = {
  /** The fence body as the model wrote it. */
  source: string;
  /** Force a theme (exports, gallery). Default: follow the app. */
  theme?: ThemeName;
  /** Ask the same model once to fix an undrawable chart. Without it, the card shows the reason and the source. */
  ask?: (prompt: string) => Promise<string>;
  /** Skip the entrance (redraws, galleries that shoot the final frame). */
  still?: boolean;
  /** The model fenced it as ```json: say so, so a person who wanted the JSON knows where it went. */
  fromJson?: boolean;
};

export const VisualCard = memo(function VisualCard({ source, theme: forced, ask, still = false, fromJson = false }: VisualCardProps) {
  const appTheme = useThemeKey();
  const theme = THEMES[forced ?? appTheme];
  const first = useMemo(() => normalizeVisual(source), [source]);
  const [fixed, setFixed] = useState<{ spec: VisualSpec; warnings: string[]; source: string } | null>(null);
  const [fixing, setFixing] = useState<'idle' | 'busy' | string[]>('idle');
  if (first.ok) return <ChartCard spec={first.spec} warnings={first.warnings} source={source} theme={theme} still={still} fromJson={fromJson}/>;
  if (fixed) return <ChartCard spec={fixed.spec} warnings={fixed.warnings} source={fixed.source} theme={theme} still={still}/>;
  const run = async () => {
    setFixing('busy');
    const r = await repairVisual(source, ask, first);
    if (r.ok) setFixed({ spec: r.spec, warnings: r.warnings, source: r.source }); else setFixing(r.errors);
  };
  const errors = Array.isArray(fixing) ? fixing : first.errors;
  return <figure className="tve-card tve-failed" data-theme-name={theme.name} style={vars(theme)}>
    <div className="tve-head"><div className="tve-kicker"><Icon name="chart"/>Chart not drawn</div></div>
    <p className="tve-reason" role="status">{errors[errors.length - 1]}</p>
    {errors.length > 1 && <ul className="tve-reasons">{errors.slice(0, -1).map((e, i) => <li key={i}>{e}</li>)}</ul>}
    {ask && fixing !== 'busy' && !Array.isArray(fixing) && <button type="button" className="tve-btn" onClick={run}>Ask Tug to fix the chart</button>}
    {fixing === 'busy' && <p className="tve-reason" role="status"><span className="tug-spin" aria-hidden="true"/>Fixing, using only the numbers already written</p>}
    <details className="tve-src"><summary>What Tug wrote</summary><pre><code>{source}</code></pre></details>
  </figure>;
});

/** Theme colors as CSS variables for the HTML parts of the card (chart marks get hex directly). */
function vars(t: VisualTheme): React.CSSProperties {
  return { ['--tve-bg' as string]: t.bg, ['--tve-surface' as string]: t.surface, ['--tve-sunk' as string]: t.sunk, ['--tve-ink' as string]: t.ink, ['--tve-ink2' as string]: t.ink2, ['--tve-muted' as string]: t.muted, ['--tve-grid' as string]: t.grid, ['--tve-axis' as string]: t.axis, ['--tve-accent' as string]: t.accent, ['--tve-good' as string]: t.good, ['--tve-bad' as string]: t.bad, ['--tve-font' as string]: t.font, ['--tve-display' as string]: t.display, colorScheme: t.name };
}

const legendSeries = (spec: VisualSpec): string[] => spec.kind === 'bar' || spec.kind === 'line' || spec.kind === 'area' ? spec.series.map(s => s.name) : spec.kind === 'scatter' ? [...new Set(spec.points.map(p => p.series))] : [];

function ChartCard({ spec, warnings, source, theme, still, fromJson = false }: { spec: VisualSpec; warnings: string[]; source: string; theme: VisualTheme; still: boolean; fromJson?: boolean }) {
  const [hidden, setHidden] = useState<Set<string>>(() => new Set());
  const [view, setView] = useState<'chart' | 'data' | 'code'>('chart');
  const [large, setLarge] = useState(false);
  const [note, setNote] = useState<{ text: string; label?: string }>({ text: '' });
  const [animate, setAnimate] = useState(() => !still && !prefersReducedMotion() && !played.has(keyOf(source)));
  const [entered] = useState(animate);
  useEffect(() => { markPlayed(source); }, [source]);
  useEffect(() => { if (!animate) return; const t = setTimeout(() => setAnimate(false), 1600); return () => clearTimeout(t); }, [animate]);
  const timer = useRef<ReturnType<typeof setTimeout>>();
  useEffect(() => () => clearTimeout(timer.current), []);
  const say = (text: string, label?: string) => { setNote({ text, label }); clearTimeout(timer.current); timer.current = setTimeout(() => setNote({ text: '' }), 2400); };
  const plot = useRef<HTMLDivElement>(null);
  const names = legendSeries(spec);
  const toggle = (name: string) => setHidden(h => {
    const next = new Set(h);
    if (next.has(name)) next.delete(name); else if (names.length - next.size > 1) next.add(name);
    return next;
  });
  const title = spec.title ?? KIND_NAMES[spec.kind];
  const fileBase = (spec.title ?? spec.kind).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 48) || 'chart';

  // An export taken during the entrance would bake in half-drawn marks: finish it first (two frames).
  const settle = async () => { if (!animate) return; setAnimate(false); await new Promise<void>(r => requestAnimationFrame(() => requestAnimationFrame(() => r()))); };
  const exportNow = () => composeExport(spec, theme, plot.current?.querySelector('svg.tve-svg') as SVGSVGElement | null, Math.max(480, plot.current?.getBoundingClientRect().width ?? 720), hidden);
  const exportSvg = async () => { await settle(); return exportNow(); };
  const actions: { icon: IconName; label: string; run: () => Promise<string> }[] = [
    { icon: 'copy', label: 'Copy image', run: async () => { const e = await exportSvg(); return (await copyImage(e.svg, e.w, e.h)) === 'image' ? 'Image copied' : 'SVG copied'; } },
    { icon: 'image', label: 'Save PNG', run: async () => { const e = await exportSvg(); const r = await saveFile({ fileName: `${fileBase}.png`, title: 'Save chart image', filter: { name: 'PNG image', extensions: ['png'] }, blob: await svgToPng(e.svg, e.w, e.h, 2), mime: 'image/png' }); return saveMessage(r); } },
    { icon: 'file', label: 'Save SVG', run: async () => { const e = await exportSvg(); return saveMessage(await saveFile({ fileName: `${fileBase}.svg`, title: 'Save chart as SVG', filter: { name: 'SVG image', extensions: ['svg'] }, text: e.svg, mime: 'image/svg+xml' })); } },
  ];

  const body = (w?: number) => <ChartBody spec={spec} theme={theme} hidden={hidden} animate={animate && !w} width={w}/>;
  return <figure className={`tve-card${entered ? ' tve-enter' : ''}`} data-kind={spec.kind} data-theme-name={theme.name} style={vars(theme)} aria-label={title}>
    <span className="tve-spine" aria-hidden="true"/>
    <div className="tve-head">
      <div className="tve-titles">
        <div className="tve-kicker"><Icon name={KIND_ICON[spec.kind]}/>{KIND_NAMES[spec.kind]}{spec.estimate && <span className="tve-badge">Estimate</span>}</div>
        {spec.title && <h3 className="tve-title">{spec.title}</h3>}
        {spec.subtitle && <p className="tve-sub">{spec.subtitle}</p>}
      </div>
      <div className="tve-tools">
        <span className="tve-note" aria-live="polite">{note.text}</span>
        <IconButton icon="table" label={view === 'data' ? 'Show chart' : 'View data'} pressed={view === 'data'} onClick={() => setView(v => v === 'data' ? 'chart' : 'data')}/>
        {view === 'chart' && actions.map(a => <IconButton key={a.label} icon={a.icon} label={a.label} done={note.label === a.label && !/Could not|Canceled/.test(note.text)}
          onClick={async () => { try { say(await a.run(), a.label); } catch { say('Could not finish. Try again.'); } }}/>)}
        {view === 'code' && <IconButton icon="copy" label="Copy code" done={note.label === 'Copy code'} onClick={async () => { try { await copyText(source); say('Code copied', 'Copy code'); } catch { say('Could not copy'); } }}/>}
        <IconButton icon="code" label={view === 'code' ? 'Show chart' : 'Show code'} pressed={view === 'code'} onClick={() => setView(v => v === 'code' ? 'chart' : 'code')}/>
        <IconButton icon="expand" label="Open larger" onClick={() => setLarge(true)}/>
      </div>
    </div>
    {view === 'chart' && names.length >= 2 && <div className="tve-legend" role="group" aria-label="Series, click to hide or show">
      {names.map((n, i) => <button key={n} type="button" className="tve-key" aria-pressed={!hidden.has(n)} onClick={() => toggle(n)}>
        <span className="tve-swatch" style={{ background: seriesColor(theme, i) }} aria-hidden="true"/>{n}
      </button>)}
    </div>}
    <div className="tve-plot" ref={plot} hidden={view !== 'chart'}>{body()}</div>
    {view === 'data' && <DataView spec={spec} onCopy={async () => { try { await copyText(toCsv(dataTable(spec))); say('Data copied as CSV'); } catch { say('Could not copy'); } }}/>}
    {view === 'code' && <pre className="tve-code"><code>{source}</code></pre>}
    <figcaption className="tve-foot">
      <span>{spec.source ? `Source: ${spec.source}` : 'Numbers from this answer'}{fromJson && <> · <button type="button" className="tve-link" onClick={() => setView('code')}>Drawn from a JSON block</button></>}</span>
      {warnings.length > 0 && <details className="tve-fixes"><summary>Tug tidied {warnings.length === 1 ? '1 thing' : `${warnings.length} things`}</summary><ul>{warnings.map((w, i) => <li key={i}>{w}</li>)}</ul></details>}
    </figcaption>
    <p className="sr-only">{describe(spec)}</p>
    {large && createPortal(<FocusedDialog className="tv-modal tve-modal" aria-label={`${title}, larger`} onClose={() => setLarge(false)}>
      <div className="tv-modal-backdrop" onClick={() => setLarge(false)}/>
      <div className="tv-modal-panel" style={vars(theme)}>
        <div className="tv-bar"><span className="tv-title">{title}</span><button type="button" className="tv-btn" onClick={() => setLarge(false)}>Close</button></div>
        <div className="tv-modal-body tve-large">{body()}</div>
      </div>
    </FocusedDialog>, document.body)}
  </figure>;
}

/** The chart itself with its hover card. Width follows the box unless fixed. */
export function ChartBody({ spec, theme, hidden = new Set(), animate = false, width: fixedWidth }: { spec: VisualSpec; theme: VisualTheme; hidden?: ReadonlySet<string>; animate?: boolean; width?: number }) {
  const [ref, measured] = useWidth(fixedWidth ?? 640);
  const width = fixedWidth ?? measured;
  const [tip, setTip] = useState<Tip | null>(null);
  const p = { theme, width, hidden, animate, onTip: setTip };
  let chart: ReactNode;
  switch (spec.kind) {
    case 'bar': case 'line': case 'area': chart = <Cartesian spec={spec} {...p}/>; break;
    case 'pie': case 'donut': chart = <Radial spec={spec} {...p}/>; break;
    case 'scatter': chart = <Scatter spec={spec} {...p}/>; break;
    case 'heatmap': chart = <Heatmap spec={spec} {...p}/>; break;
    case 'map': chart = <MapLite spec={spec} {...p}/>; break;
    case 'table': chart = <TableView spec={spec} {...p}/>; break;
    case 'kpi': chart = <KpiTiles spec={spec} {...p}/>; break;
    case 'timeline': chart = <Timeline spec={spec} {...p}/>; break;
    case 'flow': chart = <Flow spec={spec} {...p}/>; break;
  }
  return <div className={`tve-body${animate ? ' tve-animate' : ''}`} ref={ref}>
    {chart}
    {tip && <TipCard tip={tip} width={width}/>}
  </div>;
}

function TipCard({ tip, width }: { tip: Tip; width: number }) {
  let style: React.CSSProperties;
  if (tip.beside != null) {
    // Beside the hovered band: right of it in the left 60% of the chart, else left of it.
    const right = tip.x < width * 0.6;
    style = { left: right ? tip.x + tip.beside + 8 : tip.x - tip.beside - 8, top: tip.y, transform: right ? undefined : 'translateX(-100%)' };
  } else {
    const below = tip.y < 70;
    style = { left: Math.max(88, Math.min(width - 88, tip.x)), top: below ? tip.y + 14 : tip.y - 8, transform: `translate(-50%, ${below ? '0' : '-100%'})` };
  }
  return <div className="tve-tip" role="status" aria-live="polite" style={style}>
    <div className="tve-tip-title">{tip.title}</div>
    {tip.rows.map((r, i) => <div key={i} className={`tve-tip-row${r.strong ? ' strong' : ''}`}>
      {r.color ? <span className="tve-swatch" style={{ background: r.color }} aria-hidden="true"/> : <span className="tve-swatch blank" aria-hidden="true"/>}
      <span className="tve-tip-label">{r.label}</span><span className="tve-tip-value">{r.value}</span>
    </div>)}
    {tip.note && <div className="tve-tip-note">{tip.note}</div>}
  </div>;
}

function DataView({ spec, onCopy }: { spec: VisualSpec; onCopy: () => void }) {
  const t = dataTable(spec);
  const unit = spec.kind === 'bar' || spec.kind === 'line' || spec.kind === 'area' || spec.kind === 'pie' || spec.kind === 'donut' || spec.kind === 'map' || spec.kind === 'heatmap' ? spec.unit : undefined;
  return <div className="tve-data">
    <div className="tve-table-wrap"><table className="tve-table">
      <thead><tr>{t.columns.map((c, i) => <th key={i} scope="col">{c}</th>)}</tr></thead>
      <tbody>{t.rows.map((r, i) => <tr key={i}>{r.map((v, j) => j === 0 ? <th key={j} scope="row">{v ?? ''}</th> : <td key={j} className={typeof v === 'number' ? 'num' : undefined}>{typeof v === 'number' ? formatValue(v, unit) : v ?? <span className="tve-nodata">No data</span>}</td>)}</tr>)}</tbody>
    </table></div>
    <button type="button" className="tve-btn" onClick={onCopy}>Copy as CSV</button>
  </div>;
}

/**
 * A standalone SVG of what is on screen, with the title on top and the source
 * underneath, colors baked in. Tables and key numbers (HTML on screen) export
 * through the dependency-free viz renderer so they still save as an image.
 */
export function composeExport(spec: VisualSpec, theme: VisualTheme, svg: SVGSVGElement | null, width: number, hidden: ReadonlySet<string> = new Set()): { svg: string; w: number; h: number } {
  if (!svg || spec.kind === 'table' || spec.kind === 'kpi') {
    const text = renderVizSvg(toVizSpec(spec), { theme: theme.name, width: Math.round(width), estimate: spec.estimate });
    const m = /viewBox="0 0 (\d+(?:\.\d+)?) (\d+(?:\.\d+)?)"/.exec(text);
    return { svg: text, w: m ? Number(m[1]) : width, h: m ? Number(m[2]) : 400 };
  }
  const inner = standaloneSvg(svg).replace(/^<svg[^>]*>/, '').replace(/<\/svg>$/, '');
  const cw = svg.viewBox.baseVal?.width || width, ch = svg.viewBox.baseVal?.height || 300;
  const pad = 24, esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
  let y = pad;
  let head = `<text x="${pad}" y="${y + 10}" font-size="10.5" font-weight="700" letter-spacing="1.2" fill="${theme.accent}">${esc(KIND_NAMES[spec.kind].toUpperCase())}${spec.estimate ? '  ·  ESTIMATE' : ''}</text>`;
  y += 18;
  if (spec.title) { head += `<text x="${pad}" y="${y + 20}" font-family='${theme.display}' font-size="20" font-weight="600" fill="${theme.ink}">${esc(spec.title)}</text>`; y += 30; }
  if (spec.subtitle) { head += `<text x="${pad}" y="${y + 14}" font-size="13" fill="${theme.muted}">${esc(spec.subtitle)}</text>`; y += 22; }
  y += 10;
  const all = legendSeries(spec);
  const legend = all.map((n, i) => ({ n, i })).filter(e => !hidden.has(e.n));
  if (all.length >= 2) {
    let lx = pad;
    head += legend.map(({ n, i }) => { const s = `<rect x="${lx}" y="${y}" width="10" height="10" rx="3" fill="${seriesColor(theme, i)}"/><text x="${lx + 16}" y="${y + 9}" font-size="12" fill="${theme.ink2}">${esc(n)}</text>`; lx += 16 + n.length * 7 + 18; return s; }).join('');
    y += 22;
  }
  const chartY = y;
  y += ch + 12;
  const foot = `<text x="${pad}" y="${y + 12}" font-size="11" fill="${theme.muted}">${esc(spec.source ? `Source: ${spec.source}` : 'Numbers from a Tug answer')}</text>`;
  y += 24 + pad;
  const w = Math.round(cw + pad * 2), h = Math.round(y);
  const out = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" font-family='${theme.font}' style="font-variant-numeric:tabular-nums"><title>${esc(spec.title ?? KIND_NAMES[spec.kind])}</title><desc>${esc(describe(spec))}</desc><rect width="${w}" height="${h}" rx="14" fill="${theme.bg}"/>${head}<g transform="translate(${pad} ${chartY})">${inner}</g>${foot}</svg>`;
  return { svg: out, w, h };
}

/** Table and key numbers in the viz renderer's shape, for image export only. */
function toVizSpec(spec: VisualSpec): unknown {
  const base = { title: spec.title ?? KIND_NAMES[spec.kind], subtitle: spec.subtitle, units: (spec as { unit?: string }).unit, sourceNote: spec.source };
  if (spec.kind === 'table') return { ...base, type: 'table', data: { columns: spec.columns.map(c => c.name), rows: spec.rows } };
  if (spec.kind === 'kpi') return { ...base, type: 'big-number', data: { metrics: spec.metrics.map(m => ({ label: m.label, value: m.value, unit: m.unit, change: m.change })) } };
  const t = dataTable(spec);
  return { ...base, type: 'table', data: { columns: t.columns.slice(0, 8), rows: t.rows.map(r => r.slice(0, 8)) } };
}
