import { useChecklistMemory } from './checklist-memory';
import { createContext, Fragment, memo, useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { FocusedDialog } from '../../a11y/FocusedDialog';
import { createPortal } from 'react-dom';
import { ReplyFormatting } from '../../w3/ReplyFormatting';
import { Chart } from './Chart';
import { ChartSpecError, parseChartSpec, type ChartSpec } from './chart-spec';
import { copyImage, copyText, standaloneSvg, svgDataUrl } from './export';
import { Icon, IconButton, type IconName } from './icons';
import { loadKatex, loadMermaid, loadPurify, mermaidConfig, themeTokens } from './loaders';
export { CodeVisual } from './CodeBlock';
import { bestIndex, parseCompare, parseSteps, PlanSpecError, type CompareSpec, type StepsSpec } from './plan-spec';
import { LIMITS, tableCells, type VisualKind } from './segments';
import { useThemeKey } from './theme';

type RenderText = (text: string) => ReactNode;
/** renderText is a fresh closure on every streamed token; a visual only redraws when its source changes. */
const sameSource = (a: { source: string }, b: { source: string }) => a.source === b.source;

const NAMES: Record<VisualKind, string> = { mermaid: 'Diagram', chart: 'Chart', math: 'Math', steps: 'Plan', compare: 'Comparison' };
const ICONS: Record<VisualKind | 'table', IconName> = { mermaid: 'diagram', chart: 'chart', math: 'math', steps: 'plan', compare: 'table', table: 'table' };
/** Space held while a fence streams, so the thread does not jump when it draws. */
const HOLD: Record<VisualKind, number> = { mermaid: 220, chart: 346, math: 56, steps: 160, compare: 180 };
const WAITING: Record<VisualKind, string> = { chart: 'Drawing a chart', mermaid: 'Drawing a diagram', math: 'Writing math', steps: 'Laying out the steps', compare: 'Building the comparison' };

/**
 * Hold the final visual's space without exposing unfinished source.
 */
export function VisualPlaceholder({ kind }: { kind: VisualKind; source?: string }) {
  return <div className="tv-card tv-hold" data-visual={kind} style={{ minHeight: HOLD[kind] }} role="status" aria-label={WAITING[kind]}>
    <span className="tv-hold-label"><span className="tug-spin" aria-hidden="true"/>{WAITING[kind]}</span>
  </div>;
}

/** Any visual that cannot be drawn becomes its source, plainly labelled. */
export function VisualFallback({ kind, source, reason, onRetry }: { kind: VisualKind | 'code'; source: string; reason: string; onRetry?: () => void }) {
  return <div className="tv-card tv-fallback" data-visual={kind}>
    <div className="tv-bar"><span className="tv-title">{reason}</span>{onRetry && <button type="button" className="tv-btn" onClick={onRetry}>Try again</button>}</div>
    <pre className="tv-source"><code>{source}</code></pre>
  </div>;
}

type Action = { icon: IconName; label: string; run: () => Promise<string | void> | string | void };

/**
 * Card with a quiet icon toolbar: copy, show the code behind it (swapped in
 * place, the card keeps its height), and open larger. `bare` drops the card
 * for tables: the toolbar floats on hover under the table.
 */
function VisualFrame({ kind, title, source, actions = [], large, bare = false, children }: { kind: VisualKind | 'table'; title?: string; source: string; actions?: Action[]; large?: () => ReactNode; bare?: boolean; children: ReactNode }) {
  const [showSource, setShowSource] = useState(false);
  const [open, setOpen] = useState(false);
  const [note, setNote] = useState<{ text: string; label?: string }>({ text: '' });
  const [held, setHeld] = useState(0);
  const body = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>();
  useEffect(() => () => clearTimeout(timer.current), []);
  const say = (text: string, label?: string) => { setNote({ text, label }); clearTimeout(timer.current); timer.current = setTimeout(() => setNote({ text: '' }), 1600); };
  const name = title || (kind === 'table' ? 'Table' : NAMES[kind]);
  const toggle = () => { if (!showSource) setHeld(body.current?.getBoundingClientRect().height ?? 0); setShowSource(v => !v); };
  const tools = <span className="tv-tools">
    <span className="tv-note" aria-live="polite">{note.text}</span>
    {!showSource && actions.map(a => <IconButton key={a.label} icon={a.icon} label={a.label} done={note.label === a.label && !/Could not/.test(note.text)} onClick={async () => { try { const r = await a.run(); say(typeof r === 'string' ? r : 'Copied', a.label); } catch { say('Could not copy'); } }}/>)}
    {showSource && <IconButton icon="copy" label="Copy code" done={note.label === 'Copy code'} onClick={async () => { try { await copyText(source); say('Copied', 'Copy code'); } catch { say('Could not copy'); } }}/>}
    <IconButton icon="code" label="Show code" pressed={showSource} onClick={toggle}/>
    {large && <IconButton icon="expand" label="Open larger" onClick={() => setOpen(true)}/>}
  </span>;
  const content = showSource
    ? <pre className="tv-source tv-source-swap" style={{ minHeight: held || undefined }}><code>{source}</code></pre>
    : children;
  return <figure className={bare ? 'tv-bare' : 'tv-card'} data-visual={kind} data-source={showSource || undefined}>
    {!bare && <div className="tv-bar"><span className="tv-title"><Icon name={ICONS[kind]}/>{name}</span>{tools}</div>}
    <div className={bare ? 'tv-bare-body' : 'tv-body'} ref={body}><OpenLarger.Provider value={large ? () => setOpen(true) : null}>{content}</OpenLarger.Provider></div>
    {bare && <div className="tv-bare-tools">{tools}</div>}
    {open && large && <LargeView title={name} onClose={() => setOpen(false)}>{large()}</LargeView>}
  </figure>;
}

function LargeView({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  return createPortal(<FocusedDialog className="tv-modal" aria-label={`${title}, larger`} onClose={onClose}>
    <div className="tv-modal-backdrop" onClick={onClose}/>
    <div className="tv-modal-panel">
      <div className="tv-bar"><span className="tv-title">{title}</span><button type="button" className="tv-btn" onClick={onClose}>Close</button></div>
      <div className="tv-modal-body">{children}</div>
    </div>
  </FocusedDialog>, document.body);
}

/* ---------- chart ---------- */

export const ChartVisual = memo(function ChartVisual({ source }: { source: string }) {
  const parsed = useMemo<{ spec?: ChartSpec; error?: string }>(() => { try { return { spec: parseChartSpec(source) }; } catch (e) { return { error: e instanceof ChartSpecError ? e.message : 'This chart could not be drawn.' }; } }, [source]);
  useThemeKey();
  const svg = useRef<SVGSVGElement>(null);
  if (!parsed.spec) return <VisualFallback kind="chart" source={source} reason={parsed.error ?? 'This chart could not be drawn.'}/>;
  const spec = parsed.spec;
  const exportSvg = () => { const el = svg.current; if (!el) throw new Error('none'); return { text: standaloneSvg(el, themeTokens().bg), w: el.viewBox.baseVal.width, h: el.viewBox.baseVal.height }; };
  return <VisualFrame kind="chart" title={spec.title} source={source}
    actions={[
      { icon: 'image', label: 'Copy image', run: async () => { const s = exportSvg(); return (await copyImage(s.text, s.w, s.h)) === 'image' ? 'Image copied' : 'SVG copied'; } },
    ]}
    large={() => <div className="tv-large-chart"><Chart spec={spec}/></div>}>
    <Chart spec={spec} ref={svg}/>
  </VisualFrame>;
});

/* ---------- mermaid ---------- */

let renderQueue: Promise<unknown> = Promise.resolve();
let seq = 0;

/** Removes anything active from rendered SVG. It is shown as an <img>, which also never runs script. */
export function cleanSvg(svg: string): string {
  if (typeof DOMParser === 'undefined') return svg;
  const doc = new DOMParser().parseFromString(svg, 'image/svg+xml');
  const root = doc.documentElement;
  if (!root || root.nodeName.toLowerCase() !== 'svg' || doc.getElementsByTagName('parsererror').length) throw new Error('svg');
  root.querySelectorAll('script, foreignObject, iframe, object, embed, image, use[href^="http"], use[*|href^="http"]').forEach(n => n.remove());
  // A linked node keeps its box and label; only the link goes.
  root.querySelectorAll('a').forEach(a => a.replaceWith(...Array.from(a.childNodes)));
  for (const el of [root, ...Array.from(root.querySelectorAll('*'))]) {
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (name.startsWith('on') || ((name === 'href' || name.endsWith(':href')) && !attr.value.startsWith('#'))) el.removeAttribute(attr.name);
    }
  }
  // Softer nodes: rounded boxes read better on the dark canvas.
  root.querySelectorAll('g.node rect, rect.basic, rect.label-container, rect.actor, rect.note').forEach(r => { if (!r.getAttribute('rx')) { r.setAttribute('rx', '8'); r.setAttribute('ry', '8'); } });
  // Give the image a real size; mermaid writes width="100%".
  const vb = (root.getAttribute('viewBox') ?? '').split(/[\s,]+/).map(Number);
  if (vb.length === 4 && vb.every(Number.isFinite)) { root.setAttribute('width', String(Math.ceil(vb[2]))); root.setAttribute('height', String(Math.ceil(vb[3]))); root.removeAttribute('style'); }
  return new XMLSerializer().serializeToString(root);
}

/**
 * Defence in depth before cleanSvg: DOMPurify's SVG profile drops script,
 * handlers and unknown elements. The <style> mermaid writes for its theme
 * stays; the result is only ever shown as an <img>, which runs nothing.
 */
async function purifySvg(svg: string): Promise<string> {
  const purify = await loadPurify();
  if (!purify.isSupported) return svg;
  return purify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true }, ADD_TAGS: ['style'], FORBID_TAGS: ['foreignObject', 'image', 'script', 'iframe', 'animate', 'set'], FORBID_ATTR: ['xlink:href', 'src', 'srcset'] }) as string;
}

const LR = /^(\s*(?:flowchart|graph)\s+)(LR|RL)\b/m;

/**
 * A long left to right chain shrinks to unreadable text in a chat column.
 * When the drawing would need more than 1.5x the room, it is drawn top down instead.
 */
export async function renderMermaid(source: string, maxWidth = 0): Promise<{ svg: string; width: number; height: number }> {
  const first = await renderMermaidOnce(source);
  if (maxWidth > 0 && first.width > maxWidth * 1.5 && LR.test(source)) {
    try { return await renderMermaidOnce(source.replace(LR, '$1TD')); } catch { return first; }
  }
  return first;
}

async function renderMermaidOnce(source: string): Promise<{ svg: string; width: number; height: number }> {
  const run = async () => {
    const mermaid = await loadMermaid();
    mermaid.initialize(mermaidConfig());
    const id = `tv-mermaid-${++seq}`;
    // Mermaid measures temporary markup before returning its SVG. Keep that
    // work out of the visible document, including on slow first loads.
    const staging = document.createElement('div');
    staging.dataset.diagramStaging = '';
    staging.setAttribute('aria-hidden', 'true');
    staging.inert = true;
    staging.style.cssText = 'position:fixed;left:-100000px;top:0;width:1200px;max-width:none;visibility:hidden;opacity:0;pointer-events:none;overflow:hidden';
    document.body.append(staging);
    try {
      await mermaid.parse(source);
      const { svg } = await mermaid.render(id, source, staging);
      const clean = cleanSvg(await purifySvg(svg));
      const open = /^<svg[^>]*>/.exec(clean)?.[0] ?? '';
      const width = Number(/\swidth="(\d+(?:\.\d+)?)"/.exec(open)?.[1]) || 600;
      const height = Number(/\sheight="(\d+(?:\.\d+)?)"/.exec(open)?.[1]) || 300;
      return { svg: clean, width, height };
    } finally {
      staging.remove();
      document.getElementById(id)?.remove();
      document.getElementById(`d${id}`)?.remove();
    }
  };
  const next = renderQueue.then(run, run);
  renderQueue = next.catch(() => undefined);
  return next;
}

export const MermaidVisual = memo(function MermaidVisual({ source }: { source: string }) {
  const theme = useThemeKey();
  const [state, setState] = useState<{ svg?: string; width?: number; height?: number; error?: string }>({});
  const [attempt, setAttempt] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (source.length > LIMITS.mermaid) { setState({ error: 'This diagram is too large to draw.' }); return; }
    let live = true;
    setState(s => s.svg ? s : {});
    renderMermaid(source, box.current?.getBoundingClientRect().width ?? 0).then(r => { if (live) setState(r); }, () => { if (live) setState({ error: 'This diagram could not be drawn. Here is its source.' }); });
    return () => { live = false; };
  }, [source, theme, attempt]);
  if (state.error) return <div ref={box}><VisualFallback kind="mermaid" source={source} reason={state.error} onRetry={() => setAttempt(a => a + 1)}/></div>;
  if (!state.svg) return <div ref={box}><VisualPlaceholder kind="mermaid" source={source}/></div>;
  const { svg, width = 600, height = 300 } = state;
  const img = (big = false) => <img className={big ? 'tv-diagram is-large' : 'tv-diagram'} src={svgDataUrl(svg)} width={width} height={height} alt={diagramLabel(source)} draggable={false} style={{ aspectRatio: `${width} / ${height}`, ...(big ? { width: `min(100%, ${Math.round(width * 2)}px)` } : {}) }}/>;
  return <VisualFrame kind="mermaid" title={diagramTitle(source)} source={source}
    actions={[
      { icon: 'image', label: 'Copy image', run: async () => (await copyImage(withBackground(svg), width, height)) === 'image' ? 'Image copied' : 'SVG copied' },
    ]}
    large={() => <Fragment>{img(true)}<p className="tv-large-foot"><button type="button" className="tv-btn" onClick={() => void copyText(svg)}>Copy SVG</button></p></Fragment>}>
    <ExpandOnClick label="Open the diagram larger"><div className="tv-diagram-wrap" ref={box}>{img()}</div></ExpandOnClick>
  </VisualFrame>;
});

const DIAGRAM_KIND = /^\s*(flowchart|graph|sequenceDiagram|classDiagram|stateDiagram(?:-v2)?|erDiagram|gantt|pie|journey|timeline|mindmap|gitGraph|quadrantChart|xychart-beta|block-beta|sankey-beta)\b/m;
const KIND_TITLES: Record<string, string> = { flowchart: 'Flowchart', graph: 'Flowchart', sequenceDiagram: 'Sequence', classDiagram: 'Classes', stateDiagram: 'States', 'stateDiagram-v2': 'States', erDiagram: 'Data model', gantt: 'Timeline', pie: 'Pie', journey: 'Journey', timeline: 'Timeline', mindmap: 'Mind map', gitGraph: 'Branches' };
/** "title X" inside the source wins, then the diagram type. */
function diagramTitle(source: string): string {
  const own = /^\s*(?:title\s+|---\s*\n\s*title:\s*)(.{1,80})$/m.exec(source)?.[1]?.trim();
  if (own) return own;
  const k = DIAGRAM_KIND.exec(source)?.[1];
  return k && KIND_TITLES[k] ? KIND_TITLES[k] : 'Diagram';
}
const diagramLabel = (source: string) => `${diagramTitle(source)} diagram. Show code to read its steps.`;

/** The drawing itself opens the larger view, like a picture in a document. */
const OpenLarger = createContext<(() => void) | null>(null);
function ExpandOnClick({ label, children }: { label: string; children: ReactNode }) {
  const open = useContext(OpenLarger);
  // Keyboard users have the Open larger button; the click is a shortcut for the pointer.
  return <div className={open ? 'tv-click' : undefined} role="presentation" onClick={open ?? undefined} title={open ? label : undefined}>{children}</div>;
}

function withBackground(svg: string): string {
  return svg.replace(/<svg([^>]*)>/, `<svg$1><rect width="100%" height="100%" fill="${themeTokens().bg}"/>`);
}

/* ---------- math ---------- */

export const MathVisual = memo(function MathVisual({ source }: { source: string }) {
  const [state, setState] = useState<{ html?: string; error?: string }>({});
  useEffect(() => {
    if (source.length > LIMITS.math) { setState({ error: 'This formula is too long to typeset.' }); return; }
    let live = true;
    loadKatex().then(katex => {
      // trust:false keeps \href, \url and HTML extensions off. KaTeX output is escaped markup.
      const html = katex.renderToString(source, { displayMode: true, throwOnError: true, trust: false, strict: 'ignore', maxSize: 20, maxExpand: 300, output: 'htmlAndMathml' });
      if (live) setState({ html });
    }).catch(() => { if (live) setState({ error: 'This formula could not be typeset. Here is its source.' }); });
    return () => { live = false; };
  }, [source]);
  if (state.error) return <VisualFallback kind="math" source={source} reason={state.error}/>;
  if (!state.html) return <VisualPlaceholder kind="math"/>;
  return <div className="tv-math" role="math" aria-label={source}>
    <div className="tv-math-body" dangerouslySetInnerHTML={{ __html: state.html }}/>
    <button type="button" className="tv-btn tv-math-copy" onClick={() => void copyText(source).catch(() => undefined)} aria-label="Copy formula as LaTeX">Copy LaTeX</button>
  </div>;
});

/* ---------- inline math ---------- */

/** Inline formulas reserve space until their fonts and rendered markup are ready. */
export const InlineMath = memo(function InlineMath({ source }: { source: string }) {
  const [state, setState] = useState<{ source: string; html?: string; failed?: boolean }>({ source });
  useEffect(() => {
    let live = true;
    loadKatex().then(katex => {
      const out = katex.renderToString(source, { displayMode: false, throwOnError: true, trust: false, strict: 'ignore', maxSize: 10, maxExpand: 100, output: 'htmlAndMathml' });
      if (live) setState({ source, html: out });
    }).catch(() => { if (live) setState({ source, failed: true }); });
    return () => { live = false; };
  }, [source]);
  if (state.source === source && state.failed) return <span role="status" title={source}>Formula unavailable</span>;
  if (state.source !== source || !state.html) return <span className="tv-imath-wait" role="status" aria-label="Formatting formula"/>;
  return <span className="tv-imath" dangerouslySetInnerHTML={{ __html: state.html }}/>;
});

/* ---------- tasks ---------- */

/** One line of inline Markdown (bold, code, emphasis), never a block. */
function InlineText({ text, renderText }: { text: string; renderText?: RenderText }) {
  return BLOCK_START.test(text) ? <Fragment>{renderText ? renderText(text) : text}</Fragment> : <span className="tv-inline"><ReplyFormatting text={text} renderText={renderText}/></span>;
}

// Outside a scoped, completed reply the checks live only in this component.
export const TasksVisual = memo(function TasksVisual({ items, source, writing, renderText, index }: {
  index: number;
  items: { done: boolean; text: string }[]; source: string; writing: boolean; renderText?: RenderText;
}) {
  const listId = useId();
  const firstTask = useRef<HTMLInputElement>(null);
  const memory = useChecklistMemory(index);
  const [checked, setChecked] = useState(() => memory?.read() ?? items.map(item => item.done));
  function update(next: boolean[]) {
    memory?.write(next.some((value,i) => value !== items[i].done) ? next : null);
    setChecked(next);
  }
  const [note, setNote] = useState('');
  const [copying, setCopying] = useState(false);
  const done = checked.filter(Boolean).length;
  const changed = items.some((item, i) => item.done !== checked[i]);
  async function copy(remaining: boolean) {
    if (copying) return;
    const lines = source.split('\n').map((line, i) => line.replace(/\[[ xX]\]/, checked[i] ? '[x]' : '[ ]'));
    setCopying(true);
    try {
      await copyText(lines.filter((_, i) => !remaining || !checked[i]).join('\n'));
      setNote(remaining ? 'Remaining items copied' : 'Checklist copied');
    } catch {
      setNote('Could not copy. Check clipboard access and try again.');
    } finally {
      setCopying(false);
    }
  }
  return <div className="tv-tasks">
    <div className="tv-tasks-head"><span aria-live="polite">{done} of {items.length} done</span>
      <i className="tv-tasks-bar" aria-hidden="true"><b style={{ width: `${(done / items.length) * 100}%` }}/></i>
    </div>
    <ul role="list" aria-label={`Checklist, ${done} of ${items.length} done`}>{items.map((it, i) => <li key={i} data-done={checked[i] || undefined}>
      <label className="tv-task-toggle">
        <input ref={i === 0 ? firstTask : undefined} type="checkbox" checked={checked[i]} disabled={writing || copying} aria-labelledby={`${listId}-${i}`}
          onChange={() => {
            setNote('');
            update(checked.map((value, index) => index === i ? !value : value));
          }}/>
      </label>
      <span id={`${listId}-${i}`} className="tv-task-text"><InlineText text={it.text} renderText={renderText}/></span>
    </li>)}</ul>
    {!writing && <div className="tv-task-actions">
      <button type="button" className="tv-btn" aria-disabled={copying} onClick={() => void copy(false)}>Copy checklist</button>
      {done > 0 && done < items.length && <button type="button" className="tv-btn" aria-disabled={copying} onClick={() => void copy(true)}>Copy remaining ({items.length - done})</button>}
      {changed && <button type="button" className="tv-btn" disabled={copying} onClick={() => {
        firstTask.current?.focus();
        update(items.map(item => item.done));
        setNote('');
      }}>Reset</button>}
      <span role="status">{note || (changed && (memory ? 'Checks last while this chat stays open. Copy to keep them.' : 'Checks stay in this view. Copy to keep them.'))}</span>
    </div>}
  </div>;
});

/* ---------- code ---------- */

/* ---------- steps ---------- */

export const StepsVisual = memo(function StepsVisual({ source, renderText }: { source: string; renderText?: RenderText }) {
  const parsed = useMemo<{ spec?: StepsSpec; error?: string }>(() => { try { return { spec: parseSteps(source) }; } catch (e) { return { error: e instanceof PlanSpecError ? e.message : 'This plan could not be drawn.' }; } }, [source]);
  if (!parsed.spec) return <VisualFallback kind="steps" source={source} reason={parsed.error ?? ''}/>;
  const { spec } = parsed;
  const done = spec.steps.filter(s => s.status === 'done').length;
  const asText = () => spec.steps.map((s, i) => `${i + 1}. ${s.title}${s.detail ? `: ${s.detail}` : ''}${s.status === 'done' ? ' (done)' : ''}`).join('\n');
  const list = <ol className="tv-steps" role="list">{spec.steps.map((s, i) => <li key={i} data-status={s.status}>
    <span className="tv-step-mark" aria-hidden="true">{s.status === 'done' ? <Icon name="check"/> : s.status === 'blocked' ? '!' : i + 1}</span>
    <div className="tv-step-text"><b>{renderText ? renderText(s.title) : s.title}</b>{s.meta && <span className="tv-step-meta">{s.meta}</span>}{s.detail && <p>{renderText ? renderText(s.detail) : s.detail}</p>}</div>
    <span className="tv-sr">{s.status === 'done' ? 'Done' : s.status === 'now' ? 'In progress' : s.status === 'blocked' ? 'Blocked' : 'To do'}</span>
  </li>)}</ol>;
  return <VisualFrame kind="steps" title={spec.title ?? (done ? `Plan, ${done} of ${spec.steps.length} done` : `Plan, ${spec.steps.length} steps`)} source={source}
    actions={[{ icon: 'copy', label: 'Copy steps', run: async () => { await copyText(asText()); return 'Steps copied'; } }]} large={() => list}>
    {list}
  </VisualFrame>;
}, sameSource);

/* ---------- compare ---------- */

export const CompareVisual = memo(function CompareVisual({ source, renderText }: { source: string; renderText?: RenderText }) {
  const parsed = useMemo<{ spec?: CompareSpec; error?: string }>(() => { try { return { spec: parseCompare(source) }; } catch (e) { return { error: e instanceof PlanSpecError ? e.message : 'This comparison could not be drawn.' }; } }, [source]);
  if (!parsed.spec) return <VisualFallback kind="compare" source={source} reason={parsed.error ?? ''}/>;
  const { spec } = parsed;
  const md = () => [`| | ${spec.options.join(' | ')} |`, `|---|${spec.options.map(() => '---').join('|')}|`, ...spec.rows.map(r => `| ${r.label} | ${r.values.join(' | ')} |`)].join('\n');
  const grid = <div className="tv-compare" style={{ gridTemplateColumns: `minmax(96px, 0.8fr) repeat(${spec.options.length}, minmax(0, 1fr))` }} role="table" aria-label={spec.title ?? 'Comparison'}>
    <div className="tv-cmp-corner" role="columnheader"/>
    {spec.options.map((o, i) => <div key={i} role="columnheader" className="tv-cmp-head" data-pick={spec.pick === i || undefined}>{o}{spec.pick === i && <span className="tv-pick">Pick</span>}</div>)}
    {spec.rows.map((r, ri) => { const best = bestIndex(r.values, r.better); return <Fragment key={ri}>
      <div role="rowheader" className="tv-cmp-label">{r.label}</div>
      {r.values.map((v, i) => <div key={i} role="cell" className="tv-cmp-cell" data-pick={spec.pick === i || undefined} data-best={best === i || undefined}>{renderText ? renderText(v) : v}{best === i && <span className="tv-sr"> (best)</span>}</div>)}
    </Fragment>; })}
  </div>;
  return <VisualFrame kind="compare" title={spec.title} source={source} actions={[{ icon: 'copy', label: 'Copy as table', run: async () => { await copyText(md()); return 'Table copied'; } }]} large={() => grid}>
    {grid}
    {spec.why && <p className="tv-why">{spec.pick != null && <b>{spec.options[spec.pick]}. </b>}{renderText ? renderText(spec.why) : spec.why}</p>}
  </VisualFrame>;
}, sameSource);

/* ---------- sortable table ---------- */

const BLOCK_START = /^\s*(?:[-*+]\s|\d+[.)]\s|#{1,6}\s|>|```)/;
const plain = (v: string) => v.replace(/[*_`]/g, '').trim();
/** Spreadsheets run cells that start with = + - @ as formulas; a leading quote keeps them text. */
export const csvCell = (raw: string) => {
  const v = /^[=+\-@\t\r]/.test(raw) ? `'${raw}` : raw;
  return /[",\n\r]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v;
};
const numeric = (v: string) => { const t = v.replace(/[*`$€£%,\s]/g, ''); return /^-?\d+(?:\.\d+)?[kKmMbB]?$/.test(t) ? Number.parseFloat(t) * ({ k: 1e3, m: 1e6, b: 1e9 }[t.slice(-1).toLowerCase()] ?? 1) : NaN; };

export const SortableTable = memo(function SortableTable({ source, renderText }: { source: string; renderText?: RenderText }) {
  const { head, rows } = useMemo(() => { const lines = source.split('\n'); return { head: tableCells(lines[0] ?? ''), rows: lines.slice(2).map(tableCells) }; }, [source]);
  const [sort, setSort] = useState<{ col: number; dir: 1 | -1 } | null>(null);
  const cols = useMemo(() => head.slice(0, LIMITS.tableCols), [head]);
  const body = useMemo(() => rows.slice(0, LIMITS.tableRows).map(r => cols.map((_, c) => r[c] ?? '')), [rows, cols]);
  const sorted = useMemo(() => {
    if (!sort) return body;
    const { col, dir } = sort;
    const allNum = body.every(r => !r[col].trim() || Number.isFinite(numeric(r[col])));
    return [...body].sort((a, b) => dir * (allNum ? (numeric(a[col]) || 0) - (numeric(b[col]) || 0) : plain(a[col]).localeCompare(plain(b[col]), undefined, { numeric: true, sensitivity: 'base' })));
  }, [body, sort]);
  // A cell is one line of inline text: "1. Foo" stays text, it never becomes a list.
  const cell = (text: string) => BLOCK_START.test(text) ? (renderText ? renderText(text) : text) : <ReplyFormatting text={text} renderText={renderText}/>;
  const csv = () => [cols, ...body].map(r => r.map(csvCell).join(',')).join('\n');
  const numCol = cols.map((_, c) => body.length > 0 && body.every(r => !r[c].trim() || Number.isFinite(numeric(r[c]))) && body.some(r => r[c].trim()));
  const table = <div className="reply-table-wrap tv-table-wrap"><table className="reply-table tv-table">
    <thead><tr>{cols.map((h, c) => { const dir = sort?.col === c ? sort.dir : 0; if (!h.trim()) return <th key={c} scope="col"><span className="tv-sr">Row</span></th>; return <th key={c} scope="col" aria-sort={dir === 1 ? 'ascending' : dir === -1 ? 'descending' : 'none'} data-num={numCol[c] || undefined}>
      <button type="button" className="tv-sort" onClick={() => setSort(s => s?.col !== c ? { col: c, dir: 1 } : s.dir === 1 ? { col: c, dir: -1 } : null)}>{cell(h)}<span className="tv-sort-mark" aria-hidden="true">{dir === 1 ? '▲' : dir === -1 ? '▼' : '↕'}</span></button>
    </th>; })}</tr></thead>
    <tbody>{sorted.map((r, ri) => <tr key={ri}>{r.map((v, c) => <td key={c} data-num={numCol[c] || undefined}>{cell(v)}</td>)}</tr>)}</tbody>
  </table></div>;
  return <VisualFrame kind="table" bare title={`Table, ${body.length} rows`} source={source}
    actions={[{ icon: 'copy', label: 'Copy as CSV', run: async () => { await copyText(csv()); return 'CSV copied'; } }]} large={body.length >= 3 ? () => table : undefined}>
    {table}
  </VisualFrame>;
}, sameSource);
