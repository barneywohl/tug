import { Fragment, memo, useEffect, useMemo, useRef, useState } from 'react';
import { diffStat, parseDiff, parseLooseDiff, type DiffFile, type DiffLine } from './diff-spec';
import { copyText } from './export';
import { IconButton } from './icons';
import { loadHighlighter } from './loaders';
import { LIMITS } from './segments';

/** Short badge text per language family; unknown languages show their own name. */
const BADGE: Record<string, string> = {
  ts: 'TS', tsx: 'TSX', typescript: 'TS', js: 'JS', jsx: 'JSX', javascript: 'JS', mjs: 'JS', cjs: 'JS',
  py: 'PY', python: 'PY', sh: 'SH', bash: 'SH', zsh: 'SH', shell: 'SH', console: 'SH', terminal: 'SH',
  json: 'JSON', jsonc: 'JSON', rs: 'RS', rust: 'RS', swift: 'SWIFT', go: 'GO', golang: 'GO', sql: 'SQL', css: 'CSS',
  html: 'HTML', xml: 'XML', svg: 'SVG', yaml: 'YAML', yml: 'YAML', toml: 'TOML', ini: 'INI', md: 'MD', markdown: 'MD',
  java: 'JAVA', kotlin: 'KT', kt: 'KT', c: 'C', h: 'C', cpp: 'C++', 'c++': 'C++', rb: 'RB', ruby: 'RB', php: 'PHP',
  diff: 'DIFF', patch: 'DIFF',
};
/** Colour family for the badge (a token slot, so both themes stay in tune). */
const FAMILY: Record<string, string> = { TS: 'blue', TSX: 'blue', JS: 'yellow', JSX: 'yellow', PY: 'blue', SH: 'green', JSON: 'yellow', RS: 'orange', SWIFT: 'orange', GO: 'teal', SQL: 'violet', CSS: 'violet', HTML: 'orange', XML: 'orange', SVG: 'orange', YAML: 'red', TOML: 'red', INI: 'red', MD: 'grey', JAVA: 'red', KT: 'violet', C: 'blue', 'C++': 'blue', RB: 'red', PHP: 'violet', DIFF: 'green' };
const EXT: Record<string, string> = { ts: 'typescript', tsx: 'typescript', js: 'javascript', jsx: 'javascript', mjs: 'javascript', py: 'python', sh: 'bash', rs: 'rust', swift: 'swift', go: 'go', sql: 'sql', css: 'css', html: 'xml', json: 'json', yml: 'yaml', yaml: 'yaml', md: 'markdown', java: 'java', kt: 'kotlin', c: 'c', h: 'c', cpp: 'cpp', rb: 'ruby', php: 'php', toml: 'ini' };

/** Long code starts folded to this many lines, with a way to see it all. */
const FOLD_AT = 28;
const FOLD_SHOW = 20;

function useCopied() {
  const [done, setDone] = useState<'' | 'ok' | 'fail'>('');
  const timer = useRef<ReturnType<typeof setTimeout>>();
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = (text: string) => void copyText(text).then(() => setDone('ok'), () => setDone('fail')).finally(() => { clearTimeout(timer.current); timer.current = setTimeout(() => setDone(''), 1400); });
  return { done, copy };
}

function useHighlight(language: string, source: string, enabled: boolean) {
  const [html, setHtml] = useState<string | null>(null);
  useEffect(() => {
    setHtml(null);
    if (!enabled || !language || source.length > LIMITS.code) return;
    let live = true;
    loadHighlighter().then(h => {
      if (!live || !h.getLanguage(language)) return;
      // highlight.js escapes the code; only its own span classes are added.
      setHtml(h.highlight(source, { language, ignoreIllegals: true }).value);
    }).catch(() => undefined);
    return () => { live = false; };
  }, [language, source, enabled]);
  return html;
}

function CodeHeader({ language, title, meta, children }: { language: string; title?: string; meta?: React.ReactNode; children: React.ReactNode }) {
  const badge = BADGE[language] ?? (language ? language.slice(0, 6).toUpperCase() : '');
  return <div className="tv-code-head">
    <span className="tv-code-label">
      {badge && <span className="tv-lang" data-family={FAMILY[badge] ?? 'grey'}>{badge}</span>}
      {title ? <span className="tv-code-title">{title}</span> : !badge ? <span className="tv-code-title">Code</span> : null}
      {meta}
    </span>
    <span className="tv-code-tools">{children}</span>
  </div>;
}

/**
 * A code fence in Tug's frame: language badge and file name, wrap toggle,
 * copy with a check. While the fence is still open the code grows as plain
 * text in this same frame, so closing it only adds colour.
 */
export const CodeVisual = memo(function CodeVisual({ language, source, title, open = false }: { language: string; source: string; title?: string; open?: boolean }) {
  const lang = language.toLowerCase();
  const diff = useMemo(() => (!open && (lang === 'diff' || lang === 'patch')) ? (parseDiff(source) ?? parseLooseDiff(source)) : null, [lang, source, open]);
  if (diff) return <DiffVisual files={diff} source={source}/>;
  return <PlainCode language={lang} source={source} title={title} open={open}/>;
});

function PlainCode({ language, source, title, open }: { language: string; source: string; title?: string; open: boolean }) {
  const html = useHighlight(language, source, !open);
  const [wrap, setWrap] = useState(false);
  const lines = source.split('\n').length;
  // null: fold by length once the code is complete, the same live and on reload.
  const [folded, setFolded] = useState<boolean | null>(null);
  const { done, copy } = useCopied();
  const isFolded = !open && lines > FOLD_AT && (folded ?? true);
  return <div className="tv-codeblock" data-language={language || undefined} data-wrap={wrap || undefined} data-open={open || undefined} data-folded={isFolded || undefined}>
    <CodeHeader language={language} title={title} meta={lines > 1 ? <span className="tv-code-meta">{lines} lines</span> : null}>
      <span className="tv-note" aria-live="polite">{done === 'ok' ? 'Copied' : done === 'fail' ? 'Select code to copy' : ''}</span>
      <IconButton icon="wrap" label="Wrap lines" pressed={wrap} onClick={() => setWrap(w => !w)}/>
      <IconButton icon="copy" label="Copy code" done={done === 'ok'} onClick={() => copy(source)}/>
    </CodeHeader>
    <pre style={isFolded ? { maxHeight: `calc(${FOLD_SHOW} * 1.6em + 14px)` } : undefined}>{html != null ? <code className="hljs" dangerouslySetInnerHTML={{ __html: html }}/> : <code>{source}</code>}</pre>
    {isFolded && <button type="button" className="tv-fold" onClick={() => setFolded(false)}>Show all {lines} lines</button>}
  </div>;
}

/* ---------- diff ---------- */

/** The changed middle of a removed/added pair, so the eye lands on what changed. */
export function changedSpan(a: string, b: string): { a: [number, number]; b: [number, number] } | null {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const aMid = a.length - start - end, bMid = b.length - start - end;
  // A pair that shares almost nothing is a rewrite; marking all of it says nothing.
  if ((aMid === 0 && bMid === 0) || start + end < Math.min(a.length, b.length) * 0.3) return null;
  return { a: [start, a.length - end], b: [start, b.length - end] };
}

function pairs(lines: DiffLine[]): Map<DiffLine, [number, number]> {
  const out = new Map<DiffLine, [number, number]>();
  for (let i = 0; i < lines.length;) {
    if (lines[i].kind !== 'del') { i++; continue; }
    let j = i; while (j < lines.length && lines[j].kind === 'del') j++;
    let k = j; while (k < lines.length && lines[k].kind === 'add') k++;
    for (let n = 0; n < Math.min(j - i, k - j); n++) {
      const span = changedSpan(lines[i + n].text, lines[j + n].text);
      if (span) { out.set(lines[i + n], span.a); out.set(lines[j + n], span.b); }
    }
    i = k;
  }
  return out;
}

function Marked({ text, span }: { text: string; span?: [number, number] }) {
  if (!span) return <Fragment>{text || ' '}</Fragment>;
  return <Fragment>{text.slice(0, span[0])}<mark>{text.slice(span[0], span[1])}</mark>{text.slice(span[1])}</Fragment>;
}

/**
 * Wraps characters [start, end) of highlighted HTML in <mark>, across hljs spans,
 * so a changed word keeps its syntax colour. Works on the parsed DOM of
 * highlight.js output (already escaped); no model text becomes markup.
 */
export function markRange(html: string, start: number, end: number): string {
  if (typeof document === 'undefined' || end <= start) return html;
  // A template parses inertly: nothing in it loads or runs.
  const tpl = document.createElement('template');
  tpl.innerHTML = html;
  const box = tpl.content;
  let at = 0;
  const walker = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  for (let n = walker.nextNode(); n; n = walker.nextNode()) texts.push(n as Text);
  for (const t of texts) {
    const len = t.data.length, from = Math.max(start - at, 0), to = Math.min(end - at, len);
    if (from < to) {
      const mid = from > 0 ? t.splitText(from) : t;
      if (to - from < mid.data.length) mid.splitText(to - from);
      const mark = document.createElement('mark');
      mid.replaceWith(mark);
      mark.appendChild(mid);
    }
    at += len;
  }
  const out = document.createElement('div');
  out.appendChild(box);
  return out.innerHTML;
}

const langOf = (f: DiffFile) => EXT[(f.to ?? f.from ?? '').split('.').pop()?.toLowerCase() ?? ''] ?? '';

/** A ```diff drawn as a change view: file, +/- counts, old and new line numbers, the changed words marked. */
export function DiffVisual({ files, source }: { files: DiffFile[]; source: string }) {
  const [wrap, setWrap] = useState(false);
  const { done, copy } = useCopied();
  const stat = diffStat(files);
  return <div className="tv-codeblock tv-diff" data-wrap={wrap || undefined}>
    <CodeHeader language="diff" title={files.length === 1 ? fileName(files[0]) : `${files.length} files`}
      meta={<span className="tv-diff-stat" aria-label={`${stat.added} added, ${stat.removed} removed`}><b data-kind="add">+{stat.added}</b><b data-kind="del">-{stat.removed}</b></span>}>
      <span className="tv-note" aria-live="polite">{done === 'ok' ? 'Copied' : done === 'fail' ? 'Select code to copy' : ''}</span>
      <IconButton icon="wrap" label="Wrap lines" pressed={wrap} onClick={() => setWrap(w => !w)}/>
      <IconButton icon="copy" label="Copy patch" done={done === 'ok'} onClick={() => copy(source)}/>
    </CodeHeader>
    <div className="tv-diff-body">{files.map((f, fi) => <DiffFileView key={fi} file={f} showName={files.length > 1}/>)}</div>
  </div>;
}

const fileName = (f: DiffFile) => f.from && f.to && f.from !== f.to ? `${f.from} to ${f.to}` : f.to ?? f.from ?? 'Change';

function DiffFileView({ file, showName }: { file: DiffFile; showName: boolean }) {
  const lang = langOf(file);
  const [hl, setHl] = useState<Map<DiffLine, string> | null>(null);
  useEffect(() => {
    if (!lang) return;
    let live = true;
    loadHighlighter().then(h => {
      if (!live || !h.getLanguage(lang)) return;
      const m = new Map<DiffLine, string>();
      for (const k of file.hunks) for (const l of k.lines) m.set(l, h.highlight(l.text, { language: lang, ignoreIllegals: true }).value);
      setHl(m);
    }).catch(() => undefined);
    return () => { live = false; };
  }, [file, lang]);
  return <Fragment>
    {showName && <div className="tv-diff-file">{fileName(file)} <span className="tv-diff-stat"><b data-kind="add">+{file.added}</b><b data-kind="del">-{file.removed}</b></span></div>}
    {file.hunks.map((k, ki) => {
      const marks = pairs(k.lines);
      return <div key={ki} className="tv-diff-hunk" role="group" aria-label={k.header ? `Change near ${k.header}` : 'Change'}>
        {(k.header || ki > 0) && <div className="tv-diff-sep">{k.header || 'More changes'}</div>}
        {k.lines.map((l, li) => {
          const span = marks.get(l);
          const raw = hl?.get(l);
          const html = raw != null && span ? markRange(raw, span[0], span[1]) : raw;
          return <div key={li} className="tv-diff-line" data-kind={l.kind}>
            <span className="tv-diff-no" aria-hidden="true">{l.old ?? ''}</span>
            <span className="tv-diff-no" aria-hidden="true">{l.new ?? ''}</span>
            <span className="tv-diff-sign" aria-hidden="true">{l.kind === 'add' ? '+' : l.kind === 'del' ? '-' : ' '}</span>
            {l.kind !== 'ctx' && <span className="tv-sr">{l.kind === 'add' ? 'Added: ' : 'Removed: '}</span>}
            {html != null ? <code className="hljs" dangerouslySetInnerHTML={{ __html: html || ' ' }}/> : <code><Marked text={l.text} span={span}/></code>}
          </div>;
        })}
      </div>;
    })}
  </Fragment>;
}
