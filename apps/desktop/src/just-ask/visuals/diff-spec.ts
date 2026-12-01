/**
 * A ```diff (or ```patch) fence read as a unified diff: files, hunks and
 * numbered lines, so the thread can draw a real change view. Anything that is
 * not a diff returns null and stays a highlighted code block.
 */

export type DiffLine = { kind: 'add' | 'del' | 'ctx'; text: string; old?: number; new?: number };
export type DiffHunk = { header: string; lines: DiffLine[] };
export type DiffFile = { from?: string; to?: string; hunks: DiffHunk[]; added: number; removed: number };

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/;
const MAX_LINES = 4000;
const HEADER_NOISE = /^(index |new file mode|deleted file mode|similarity index|rename (from|to) |old mode|new mode|Binary files)/;

const path = (raw: string) => {
  const p = raw.replace(/\t.*$/, '').trim();
  return p === '/dev/null' ? undefined : p.replace(/^[ab]\//, '');
};

export function parseDiff(source: string): DiffFile[] | null {
  const lines = source.replace(/\n+$/, '').split('\n');
  if (lines.length > MAX_LINES) return null;
  const files: DiffFile[] = [];
  let file: DiffFile | null = null;
  let hunk: DiffHunk | null = null;
  let oldNo = 0, newNo = 0, oldLeft = 0, newLeft = 0;
  const fresh = (): DiffFile => { const f: DiffFile = { hunks: [], added: 0, removed: 0 }; files.push(f); return f; };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    // A new file starts with "--- x" then "+++ y". Anywhere else a leading - or + is a changed line.
    const fileHeader = line.startsWith('diff --git ') || (line.startsWith('--- ') && lines[i + 1]?.startsWith('+++ '));
    // The @@ counts say how many lines belong to a hunk. Models often get them wrong, so a
    // change line right after the count runs out still belongs to the hunk.
    const nextHunk = line.startsWith('@@ ') && HUNK.test(line);
    if (hunk && file && !fileHeader && !nextHunk && (oldLeft > 0 || newLeft > 0 || /^[-+ ]/.test(line))) {
      if (line.startsWith('\\')) continue; // "\ No newline at end of file"
      if (line.startsWith('+')) { hunk.lines.push({ kind: 'add', text: line.slice(1), new: newNo++ }); file.added++; newLeft--; continue; }
      if (line.startsWith('-')) { hunk.lines.push({ kind: 'del', text: line.slice(1), old: oldNo++ }); file.removed++; oldLeft--; continue; }
      if (line.startsWith(' ') || line === '') { hunk.lines.push({ kind: 'ctx', text: line.slice(1), old: oldNo++, new: newNo++ }); oldLeft--; newLeft--; continue; }
      return null;
    }
    if (line.startsWith('\\')) continue;
    if (line.startsWith('diff --git ')) { file = fresh(); hunk = null; continue; }
    if (line.startsWith('--- ') && fileHeader) { if (!file || file.hunks.length || file.from !== undefined) file = fresh(); file.from = path(line.slice(4)) ?? ''; hunk = null; continue; }
    if (line.startsWith('+++ ') && file && !hunk) { file.to = path(line.slice(4)); continue; }
    const h = HUNK.exec(line);
    if (h) {
      file ??= fresh();
      oldNo = Number(h[1]); newNo = Number(h[3]);
      oldLeft = h[2] === undefined ? 1 : Number(h[2]); newLeft = h[4] === undefined ? 1 : Number(h[4]);
      hunk = { header: h[5]?.trim() ?? '', lines: [] };
      file.hunks.push(hunk);
      continue;
    }
    if (HEADER_NOISE.test(line) || !line.trim()) continue;
    return null;
  }
  const real = files.filter(f => f.hunks.some(k => k.lines.length));
  for (const f of real) if (f.from === '') f.from = undefined;
  return real.length ? real : null;
}

/**
 * A fence that is only + and - lines (no headers) is still a change. It is
 * drawn as one unnamed hunk numbered from 1.
 */
export function parseLooseDiff(source: string): DiffFile[] | null {
  const lines = source.replace(/\n+$/, '').split('\n');
  if (!lines.length || lines.length > MAX_LINES || !lines.every(l => /^[-+ ]/.test(l) || l === '')) return null;
  if (!lines.some(l => l.startsWith('+')) && !lines.some(l => l.startsWith('-'))) return null;
  const old = lines.filter(l => !l.startsWith('+')).length, now = lines.filter(l => !l.startsWith('-')).length;
  return parseDiff(`@@ -1,${old} +1,${now} @@\n${lines.join('\n')}`);
}

export const diffStat = (files: DiffFile[]) => files.reduce((s, f) => ({ added: s.added + f.added, removed: s.removed + f.removed }), { added: 0, removed: 0 });
