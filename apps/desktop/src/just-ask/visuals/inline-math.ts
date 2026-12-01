/**
 * Inline $...$ math inside plain text. Prices must stay prices, so the rules
 * follow Pandoc and add one: the opening $ is not followed by a space or a
 * digit, the closing $ is not preceded by a space and not followed by a digit.
 * "$1000 at 5% ends near $1647" stays text; "over $n$ years" is math.
 */
export type InlinePart = string | { math: string };

const MAX = 300;

export function splitInlineMath(text: string): InlinePart[] {
  if (!text.includes('$')) return [text];
  const out: InlinePart[] = [];
  let plain = '';
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === '\\' && text[i + 1] === '$') { plain += '$'; i++; continue; }
    if (ch !== '$') { plain += ch; continue; }
    // $$ is display math (handled as its own block) or a typo; never inline.
    if (text[i + 1] === '$') { const run = /^\$+/.exec(text.slice(i))![0]; plain += run; i += run.length - 1; continue; }
    const next = text[i + 1];
    if (!next || /[\s\d]/.test(next)) { plain += ch; continue; }
    let close = -1;
    for (let j = i + 1; j < text.length && j - i <= MAX; j++) {
      if (text[j] === '\n') break;
      if (text[j] === '$' && text[j + 1] !== '$' && text[j - 1] !== '\\' && !/\s/.test(text[j - 1]) && !/\d/.test(text[j + 1] ?? '')) { close = j; break; }
    }
    if (close < 0) { plain += ch; continue; }
    if (plain) out.push(plain);
    plain = '';
    out.push({ math: text.slice(i + 1, close) });
    i = close;
  }
  if (plain) out.push(plain);
  return out;
}
