import { Fragment, useEffect, useRef, useState, type ReactNode } from "react";
import "./reply-table.css";

function CodeBlock({ code, language }: { code: string; language: string }) {
  const [status, setStatus] = useState("Copy code");
  const reset = useRef<ReturnType<typeof setTimeout>>();
  useEffect(() => () => clearTimeout(reset.current), []);
  return <div className="chat-code-block"><div className="chat-code-tools"><span>{language || "Code"}</span><button type="button" aria-label="Copy code" onClick={() => {
    if (!navigator.clipboard?.writeText) { setStatus("Select code to copy"); return; }
    void navigator.clipboard.writeText(code).then(() => { setStatus("Copied"); clearTimeout(reset.current); reset.current = setTimeout(() => setStatus("Copy code"), 1500); }, () => setStatus("Select code to copy"));
  }}>{status}</button></div><pre><code>{code}</code></pre></div>;
}

// Deliberately small Markdown subset. Model output is text, never HTML, and
// links stay text so an answer cannot create executable or tracking URLs.
// [label](url) keeps both as inert text; the URL stays visible so nothing is hidden behind a label.
const linkText = (text: string) => text.replace(/\[([^\]\n]+)\]\(((?:https?:\/\/|#|\/)[^\s)]*)\)/g, "$1 ($2)");
// fable-app-deep-eval 14: "Dear \[Supplier's Name]" reads "Dear [Supplier's Name]". An escaped * stays a star, not emphasis.
const STAR = "\uE000";
const unescape = (text: string) => text.split(/(`[^`\n]+`)/).map((part, i) => i % 2 ? part : part.replace(/\\([[\]()#_>])/g, "$1").replace(/\\\*/g, STAR)).join("");
const stars = (renderText: (text: string) => ReactNode) => (text: string) => renderText(text.split(STAR).join("*"));

function inline(source: string, show: (text: string) => ReactNode): ReactNode[] {
  const text = unescape(source), renderText = stars(show);
  return linkText(text).split(/(`[^`\n]+`|\*\*\*[^*\n]+\*\*\*|\*\*[^*\n]+\*\*|\*[^*\n]+\*)/g).map((part, i) => {
    if (/^`[^`\n]+`$/.test(part)) return <code key={i}>{part.slice(1, -1).split(STAR).join("*")}</code>;
    if (/^\*\*\*[^*\n]+\*\*\*$/.test(part)) return <strong key={i}><em>{renderText(part.slice(3, -3))}</em></strong>;
    if (/^(?:\*\*[^*\n]+\*\*)$/.test(part)) return <strong key={i}>{renderText(part.slice(2, -2))}</strong>;
    if (/^(?:\*[^*\n]+\*)$/.test(part)) return <em key={i}>{renderText(part.slice(1, -1))}</em>;
    return <Fragment key={i}>{renderText(part)}</Fragment>;
  });
}

/** An unfinished delimiter already owns its style. It never flashes as raw text. */
function partialInline(raw: string, show: (text: string) => ReactNode): ReactNode[] {
  const renderText = stars(show);
  const text = linkText(unescape(raw)).replace(/\*\*\*([^*\n]+)\*\*\*/g, "**$1**");
  const out: ReactNode[] = [];
  let start = 0;
  for (let at = 0; at < text.length; at++) {
    const mark = text.startsWith('**', at) ? '**' : text[at] === '`' ? '`' : text[at] === '*' ? '*' : '';
    if (!mark) continue;
    if (at > start) out.push(<Fragment key={start}>{renderText(text.slice(start, at))}</Fragment>);
    const close = text.indexOf(mark, at + mark.length);
    const value = text.slice(at + mark.length, close < 0 ? undefined : close);
    if (value) out.push(mark === '**' ? <strong key={at}>{renderText(value.replace(/\*$/, ''))}</strong> : mark === '`' ? <code key={at}>{value}</code> : <em key={at}>{renderText(value)}</em>);
    at = close < 0 ? text.length : close + mark.length - 1;
    start = at + 1;
  }
  if (start < text.length) out.push(<Fragment key={start}>{renderText(text.slice(start))}</Fragment>);
  return out;
}

const LIST_ITEM = /^\s*(?:[-*+] |\d+[.)] )/;
const indent = (line: string) => line.length - line.trimStart().length;

/** One list per marker type at the shallowest indent; deeper items nest inside the item above them. */
function list(lines: string[], format: typeof inline, renderText: (text: string) => ReactNode): ReactNode[] {
  const out: ReactNode[] = [];
  const base = Math.min(...lines.map(indent));
  for (let i = 0; i < lines.length;) {
    const ordered = /^\s*\d/.test(lines[i]);
    const start = ordered ? Number.parseInt(lines[i].trim(), 10) : 1;
    const pattern = ordered ? /^\s*\d+[.)] / : /^\s*[-*+] /;
    const items: ReactNode[] = [];
    while (i < lines.length && (!items.length || indent(lines[i]) <= base) && pattern.test(lines[i])) {
      const text = lines[i++].replace(pattern, "");
      const children: string[] = [];
      while (i < lines.length && indent(lines[i]) > base) children.push(lines[i++]);
      items.push(<li key={items.length}>{format(text, renderText)}{children.length ? list(children, format, renderText) : null}</li>);
    }
    if (!items.length) { i++; continue; }
    out.push(ordered ? <ol key={out.length} start={start === 1 ? undefined : start}>{items}</ol> : <ul key={out.length}>{items}</ul>);
  }
  return out;
}

export function ReplyFormatting({ text, renderText = text => text, partial = false }: { text: string; renderText?: (text: string) => ReactNode; partial?: boolean }) {
  const format = partial ? partialInline : inline;
  const lines = text.split("\n");
  const blocks: ReactNode[] = [];
  let paragraph: string[] = [];
  function flush() {
    // Blank lines at a paragraph's edges would add gaps beside lists, headings and code.
    while (paragraph.length && !paragraph[0].trim()) paragraph.shift();
    while (paragraph.length && !paragraph[paragraph.length - 1].trim()) paragraph.pop();
    // fable-app-deep-eval 14: a draft keeps its shape. A blank line starts a new paragraph and a single line break
    // stays a line break ("Dear Sam," then the body), never one run-on block.
    const parts: string[][] = [[]];
    for (const line of paragraph) { if (line.trim()) parts[parts.length - 1].push(line); else if (parts[parts.length - 1].length) parts.push([]); }
    for (const part of parts.filter(p => p.length)) blocks.push(<p key={blocks.length}>{part.map((line, i) => <Fragment key={i}>{i ? <br/> : null}{format(line, renderText)}</Fragment>)}</p>);
    paragraph = [];
  }
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    // Wait for enough of a block prefix to know its shape. The same parser is
    // used at completion and Stop, so the last paint cannot change the tree.
    if (partial && i === lines.length - 1 && /^\s*(?:`{1,2}|```[^\n]*|#{1,6}|[-*+]|\d{1,3}[.)]?|>)$/.test(line)) break;
    if (/^\s*```/.test(line)) {
      flush();
      const language = line.trim().slice(3).trim();
      const code: string[] = [];
      while (++i < lines.length && !/^\s*```/.test(lines[i])) {
        if (partial && i === lines.length - 1 && /^\s*`{1,2}$/.test(lines[i])) break;
        code.push(lines[i]);
      }
      blocks.push(<CodeBlock key={blocks.length} code={code.join("\n")} language={language} />);
    } else if (/^\s*\|.*\|\s*$/.test(line) && i + 1 < lines.length && /^\s*\|[\s:|-]*-[\s:|-]*\|\s*$/.test(lines[i + 1])) {
      flush();
      const cells = (l: string) => l.trim().replace(/^\|/, "").replace(/\|$/, "").split("|").map(c => c.trim());
      const head = cells(line), rows: string[][] = [];
      i += 2;
      while (i < lines.length && /^\s*\|.*\|\s*$/.test(lines[i])) rows.push(cells(lines[i++]));
      i--;
      blocks.push(<div key={blocks.length} className="reply-table-wrap"><table className="reply-table"><thead><tr>{head.map((h, c) => <th key={c} scope="col">{inline(h, renderText)}</th>)}</tr></thead>
        <tbody>{rows.map((r, ri) => <tr key={ri}>{head.map((_, c) => <td key={c}>{inline(r[c] ?? "", renderText)}</td>)}</tr>)}</tbody></table></div>);
    } else if (/^#{1,6}\s+/.test(line)) {
      flush();
      blocks.push(<h3 key={blocks.length}>{format(line.replace(/^#{1,6}\s+/, ""), renderText)}</h3>);
    } else if (/^>/.test(line)) {
      flush();
      const quoted: string[] = [];
      while (i < lines.length && /^>/.test(lines[i])) quoted.push(lines[i++].replace(/^> ?/, ""));
      i--;
      blocks.push(<blockquote key={blocks.length}><ReplyFormatting text={quoted.join("\n")} renderText={renderText} partial={partial}/></blockquote>);
    } else if (LIST_ITEM.test(line)) {
      flush();
      const items: string[] = [];
      while (i < lines.length && LIST_ITEM.test(lines[i])) items.push(lines[i++]);
      i--;
      blocks.push(<Fragment key={blocks.length}>{list(items, format, renderText)}</Fragment>);
    } else paragraph.push(line);
  }
  flush();
  return <Fragment>{blocks}</Fragment>;
}
