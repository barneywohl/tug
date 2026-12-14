import { Fragment, lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, type ReactNode } from 'react';
import { ReplyFormatting } from '../../w3/ReplyFormatting';
import { splitInlineMath } from './inline-math';
import { hasVisuals, splitReply, type Segment } from './segments';
import { ChartVisual, CodeVisual, CompareVisual, InlineMath, MathVisual, MermaidVisual, SortableTable, StepsVisual, TasksVisual, VisualPlaceholder } from './Visuals';
import './visuals.css';
import { visualsEngineOn } from '../../visuals-engine/flag';
import { isChartJson } from '../../visuals-engine/normalize';

const useIsoLayoutEffect = typeof window === 'undefined' ? useEffect : useLayoutEffect;

/** The visuals engine loads only when its flag is on and a chart appears, so the flag-off bundle path is unchanged. */
const LazyVisualCard = lazy(() => import('../../visuals-engine/VisualCard').then(m => ({ default: m.VisualCard })));
function EngineChart({ source, fromJson = false }: { source: string; fromJson?: boolean }) {
  return <Suspense fallback={<VisualPlaceholder kind="chart" source={source}/>}><LazyVisualCard source={source} fromJson={fromJson}/></Suspense>;
}

/**
 * partial: the Markdown parser's streaming mode (the thread keeps it on through completion so the last paint matches).
 * writing: the reply is still arriving. Open visual fences and unfinished table rows wait only while this is true.
 */
type Props = { text: string; partial?: boolean; writing?: boolean; renderText?: (text: string) => ReactNode };

/**
 * A Tug reply with its visuals drawn: ```mermaid, ```chart, ```math or $$,
 * inline $x$, ```steps, ```compare, ```diff, task lists, sortable tables and
 * highlighted code. Everything else is the same Markdown the thread already renders.
 *
 * Streaming: only the last block re-renders as tokens arrive; earlier blocks
 * are memoised. A visual's fence holds its space until it closes, then draws
 * once. Plain code grows in its final frame and gains colour when it closes.
 */
export const TugVisualReply = memo(function TugVisualReply({ text, partial = false, writing = partial, renderText }: Props) {
  // renderText is a fresh closure on every token. Read the latest through a ref so finished blocks keep their memo.
  // Finished blocks keep the renderText they were drawn with; Tug's renderers are pure text formatters.
  const latest = useRef(renderText);
  useIsoLayoutEffect(() => { latest.current = renderText; });
  const hasDollar = text.includes('$');
  const plainText = useCallback((t: string): ReactNode => latest.current ? latest.current(t) : t, []);
  const withMath = useCallback((t: string): ReactNode => {
    const parts = splitInlineMath(t);
    if (parts.length === 1 && typeof parts[0] === 'string') return plainText(t);
    return <Fragment>{parts.map((p, i) => typeof p === 'string' ? <Fragment key={i}>{plainText(p)}</Fragment> : <InlineMath key={i} source={p.math}/>)}</Fragment>;
  }, [plainText]);
  const rt = hasDollar ? withMath : renderText ? plainText : undefined;
  const segments = useMemo(() => hasVisuals(text) ? splitReply(text, { partial: writing }) : null, [text, writing]);
  if (!segments) return <ReplyFormatting text={text} partial={partial} renderText={rt}/>;
  const last = segments.length - 1;
  return <Fragment>{segments.map((s, i) => <SegmentView key={`${i}:${s.kind}`} index={i} segment={s} partial={partial && i === last} writing={writing && i === last} renderText={rt}/>)}</Fragment>;
});

const segmentKey = (s: Segment) => s.kind === 'markdown' ? s.text : s.kind === 'widget' ? `${s.open}:${s.source}` : s.kind === 'visual' ? `${s.visual}:${s.open}:${s.source}` : s.kind === 'code' ? `${s.language}:${s.open}:${s.title ?? ''}:${s.source}` : s.source;

/** Earlier blocks do not re-render while the last one streams. */
const SegmentView = memo(function SegmentView({ index, segment: s, partial, writing, renderText }: { index: number; segment: Segment; partial: boolean; writing: boolean; renderText?: Props['renderText'] }) {
  switch (s.kind) {
    case 'widget': return <pre>{s.source}</pre>;
    case 'markdown': return <ReplyFormatting text={s.text} partial={partial} renderText={renderText}/>;
    case 'code':
      // Small models often fence a chart spec as ```json. With the engine on, draw it when it is plainly a chart.
      if (!s.open && /^json5?$/i.test(s.language) && visualsEngineOn() && isChartJson(s.source)) return <EngineChart source={s.source} fromJson/>;
      return <CodeVisual language={s.language} source={s.source} title={s.title} open={s.open && writing}/>;
    case 'table': return <SortableTable source={s.source} renderText={renderText}/>;
    case 'tasks': return <TasksVisual index={index} key={s.source} writing={writing} items={s.items} source={s.source} renderText={renderText}/>;
    case 'visual':
      // Open while streaming: hold the space. Open at the end of a finished reply: the model forgot to close it, so draw what is there.
      if (s.open && writing) return <VisualPlaceholder kind={s.visual} source={s.source}/>;
      switch (s.visual) {
        // Visuals engine (flag VITE_HB_TUG_VISUALS_ENGINE, default off): one renderer for every chart kind.
        case 'chart': return visualsEngineOn() ? <EngineChart source={s.source}/> : <ChartVisual source={s.source}/>;
        case 'mermaid': return <MermaidVisual source={s.source}/>;
        case 'math': return <MathVisual source={s.source}/>;
        case 'steps': return <StepsVisual source={s.source} renderText={renderText}/>;
        case 'compare': return <CompareVisual source={s.source} renderText={renderText}/>;
      }
  }
  return null;
}, (a, b) => a.partial === b.partial && a.writing === b.writing && a.segment.kind === b.segment.kind && segmentKey(a.segment) === segmentKey(b.segment) && !!a.renderText === !!b.renderText);
