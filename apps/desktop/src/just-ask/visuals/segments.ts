/**
 * Splits a Tug reply into Markdown text and visual blocks.
 *
 * Model output is data. Nothing here evaluates it; a block only says which
 * renderer may draw it. A fence that has not closed yet stays `open`, so the
 * thread can hold its space and draw it once, when the fence closes.
 */

import { parseWidget } from '../widgets/spec';

export type VisualKind = 'mermaid' | 'chart' | 'math' | 'steps' | 'compare';

export type Segment =
  | { kind: 'markdown'; text: string }
  | { kind: 'widget'; source: string; open: boolean }
  | { kind: 'visual'; visual: VisualKind; source: string; open: boolean }
  | { kind: 'code'; language: string; source: string; open: boolean; title?: string }
  | { kind: 'table'; head: string[]; rows: string[][]; source: string }
  | { kind: 'tasks'; items: { done: boolean; text: string }[]; source: string };

/** Fence words Tug may use for each visual. */
const VISUAL_LANGS: Record<string, VisualKind> = {
  mermaid: 'mermaid',
  chart: 'chart',
  math: 'math', latex: 'math', katex: 'math', tex: 'math',
  steps: 'steps',
  compare: 'compare', comparison: 'compare',
};

/** Hard limits. Past these a block is shown as plain source. */
export const LIMITS = {
  reply: 200_000,
  mermaid: 12_000,
  chart: 40_000,
  math: 4_000,
  steps: 8_000,
  compare: 12_000,
  code: 80_000,
  tableRows: 400,
  tableCols: 12,
};

export function visualKind(language: string): VisualKind | null {
  return VISUAL_LANGS[language.trim().toLowerCase()] ?? null;
}

/** Fence words that mean "this is Markdown", and words that mean "plain text". */
const PROSE_LANGS = new Set(['md', 'markdown']);
const PLAIN_LANGS = new Set(['', 'text', 'txt', 'plain', 'plaintext']);
/** Sentences or a Markdown table, not code: no shebang, prompt, braces, indentation or code keywords. */
function proseBody(body: string[]): boolean {
  const rows = body.filter(l => l.trim());
  if (!rows.length) return false;
  if (rows.some(l => /^(?:\s{2,}|\t|#!|\$ |[{}<;\[\]]|(?:import|from|def|class|function|const|let|var|return|if|for|while|SELECT|sudo|npm|pip|git)\b)|[;{}]\s*$|[├└│]/.test(l))) return false;
  return rows.some(l => TABLE_ROW.test(l)) || rows.every(l => l.trim().split(/\s+/).length >= 3);
}
const FENCE = /^(\s{0,3})(`{3,}|~{3,})\s*([^`\s]*)([^`]*)$/;
const TASK = /^\s{0,3}[-*+] \[([ xX])\]\s+(.*)$/;

/** ```ts title="src/a.ts" or ```ts src/a.ts: the file name shown in the code header. */
export function fenceTitle(meta: string): string | undefined {
  const m = /\btitle=(?:"([^"]{1,120})"|'([^']{1,120})'|(\S{1,120}))/.exec(meta) ?? /^\s*([\w./@-]+\.[\w]{1,8})\s*$/.exec(meta);
  const t = m && (m[1] ?? m[2] ?? m[3]);
  return t ? t.replace(/[\u0000-\u001f]/g, '').trim() || undefined : undefined;
}
const TABLE_ROW = /^\s*\|.*\|\s*$/;
const TABLE_RULE = /^\s*\|[\s:|-]*-[\s:|-]*\|\s*$/;

/** True when line `at` is a finished row of a table that already has its header and rule. */
function isTableBody(lines: string[], at: number): boolean {
  let j = at;
  while (j > 0 && TABLE_ROW.test(lines[j - 1])) j--;
  // j is the first line of the run of rows: a table needs a header then a rule there.
  return at >= j + 2 && TABLE_RULE.test(lines[j + 1]);
}

export function tableCells(line: string): string[] {
  return line.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map(cell => cell.trim());
}

/**
 * `partial` means the reply is still streaming: a table only takes rows that
 * have ended (a trailing `|`), and the last unfinished line stays Markdown.
 */
export function splitReply(input: string, { partial = false }: { partial?: boolean } = {}): Segment[] {
  const text = input.length > LIMITS.reply ? input.slice(0, LIMITS.reply) : input;
  const lines = text.split('\n');
  // While streaming, hold back trailing table lines until the table is real, so pipes never flash as text.
  if (partial) {
    let end = lines.length;
    const fences = lines.filter(l => FENCE.test(l)).length;
    // Inside an open code fence a leading | is code (a shell pipe), not a table.
    if (fences % 2 === 0) while (end > 0 && /^\s*\|/.test(lines[end - 1]) && !(TABLE_ROW.test(lines[end - 1]) && isTableBody(lines, end - 1))) end--;
    lines.length = end;
  }
  const out: Segment[] = [];
  let markdown: string[] = [];
  const flush = () => {
    if (markdown.length && markdown.some(line => line.trim())) out.push({ kind: 'markdown', text: markdown.join('\n') });
    markdown = [];
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fence = FENCE.exec(line);
    if (fence) {
      const start = i;
      const marker = fence[2];
      const language = fence[3].toLowerCase();
      const body: string[] = [];
      let open = true;
      while (++i < lines.length) {
        const close = lines[i].trim();
        if (close.startsWith(marker[0].repeat(marker.length)) && /^(`{3,}|~{3,})$/.test(close) && close[0] === marker[0]) { open = false; break; }
        body.push(lines[i]);
      }
      // While streaming, a last line of only fence characters is a closing fence still being typed.
      if (open && partial && body.length && new RegExp(`^\\s*\\${marker[0]}{1,${marker.length}}\\s*$`).test(body[body.length - 1])) body.pop();
      // Prose that came wrapped in a fence (Apple's model often writes ```md around a plain answer, fable-app-walk P2-8):
      // a markdown fence, or a reply that is only a plain-text fence, reads as prose and tables, not a code box.
      // Only a fence that is the whole reply: "Here is your README: ```markdown" keeps its raw source and Copy button,
      // and an untagged fence unwraps only when its body reads like prose, never a script or a tree.
      const whole = !lines.slice(0, start).some(l => l.trim()) && !lines.slice(i + 1).some(l => l.trim());
      // A Markdown or untagged fence holding only a table is a table wherever it sits (fable-app-deep-eval 1):
      // "Here is a plan:" then ```markdown | Meal | ... draws the table, and rows draw as they end while streaming.
      const rows = body.filter(l => l.trim());
      const onlyTable = (PROSE_LANGS.has(language) || PLAIN_LANGS.has(language)) && rows.length >= 2 && TABLE_ROW.test(rows[0]) && TABLE_RULE.test(rows[1]) && rows.every(l => TABLE_ROW.test(l) || (open && partial && l === rows[rows.length - 1] && /^\s*\|/.test(l)));
      if (onlyTable || (whole && (PROSE_LANGS.has(language) || (PLAIN_LANGS.has(language) && !(open && partial) && proseBody(body))))) {
        // A row still being typed waits off screen, so pipes never flash as text.
        if (onlyTable && open && partial && !TABLE_ROW.test(body[body.length - 1] ?? '')) body.pop();
        lines.splice(start, i - start + (open ? 0 : 1), ...body);
        i = start - 1;
        continue;
      }
      const source = body.join('\n');
      const visual = visualKind(language);
      flush();
      // Plain code that has not closed yet grows as text inside the same frame it ends in.
      if (language === 'tug-widget' || (language === 'json' && !open && parseWidget(source))) out.push({ kind: 'widget', source, open });
      else if (visual) out.push({ kind: 'visual', visual, source, open });
      else out.push({ kind: 'code', language, source, open, title: fenceTitle(fence[4] ?? '') });
      continue;
    }

    // $$ display math on its own lines.
    if (/^\s*\$\$/.test(line)) {
      const inline = /^\s*\$\$(.+)\$\$\s*$/.exec(line);
      if (inline) { flush(); out.push({ kind: 'visual', visual: 'math', source: inline[1].trim(), open: false }); continue; }
      if (/^\s*\$\$\s*$/.test(line) || /^\s*\$\$[^$]*$/.test(line) || (partial && i === lines.length - 1)) {
        const first = line.trim().slice(2);
        const body: string[] = first ? [first] : [];
        let open = true;
        let j = i;
        while (++j < lines.length) {
          const l = lines[j];
          if (/\$\$\s*$/.test(l)) { const before = l.replace(/\$\$\s*$/, ''); if (before.trim()) body.push(before); open = false; break; }
          body.push(l);
        }
        flush();
        out.push({ kind: 'visual', visual: 'math', source: body.join('\n').trim(), open });
        i = j;
        continue;
      }
    }

    // GitHub task lists: - [ ] and - [x], drawn as a checklist.
    if (TASK.test(line)) {
      const items: { done: boolean; text: string }[] = [];
      const source: string[] = [];
      let j = i;
      while (j < lines.length && TASK.test(lines[j])) { const m = TASK.exec(lines[j])!; items.push({ done: m[1] !== ' ', text: m[2] }); source.push(lines[j]); j++; }
      flush();
      out.push({ kind: 'tasks', items, source: source.join('\n') });
      i = j - 1;
      continue;
    }

    // GitHub tables: header, rule, then rows that have ended.
    if (TABLE_ROW.test(line) && i + 1 < lines.length && TABLE_RULE.test(lines[i + 1])) {
      const head = tableCells(line);
      const rows: string[][] = [];
      const source = [line, lines[i + 1]];
      let j = i + 2;
      while (j < lines.length && TABLE_ROW.test(lines[j])) { rows.push(tableCells(lines[j])); source.push(lines[j]); j++; }
      flush();
      out.push({ kind: 'table', head, rows, source: source.join('\n') });
      i = j - 1;
      continue;
    }

    markdown.push(line);
  }
  flush();
  return out;
}

/**
 * For renderers that parse fences themselves: while a reply streams, cut off a
 * trailing fence that has not closed yet, so it can be held (visual) or grown
 * (code) here instead of being drawn half written.
 */
export function openFenceTail(text: string): { head: string; tail: string } | null {
  const lines = text.split('\n');
  let open = -1, marker = '';
  lines.forEach((line, i) => {
    const m = FENCE.exec(line);
    if (open < 0 && m) { open = i; marker = m[2]; }
    else if (open >= 0 && line.trim().startsWith(marker[0].repeat(marker.length)) && /^(`{3,}|~{3,})$/.test(line.trim()) && line.trim()[0] === marker[0]) open = -1;
  });
  return open < 0 ? null : { head: lines.slice(0, open).join('\n'), tail: lines.slice(open).join('\n') };
}

/** True when a reply has anything this module draws differently from plain Markdown. */
export function hasVisuals(text: string): boolean {
  return /(^|\n)\s{0,3}(```|~~~)|(^|\n)\s*\$\$|(^|\n)\s*\|.*\|\s*\n\s*\|[\s:|-]*-|(^|\n)\s{0,3}[-*+] \[[ xX]\]\s/.test(text);
}
