/**
 * Heavy libraries load only when a reply first needs them, from chunks that
 * ship inside the app (never a CDN). Each loader is cached, and a failed load
 * can be retried.
 */
import type { MermaidConfig } from 'mermaid';

type Mermaid = typeof import('mermaid').default;
type Katex = typeof import('katex').default;
type Hljs = typeof import('highlight.js/lib/core').default;

function once<T>(load: () => Promise<T>): () => Promise<T> {
  let p: Promise<T> | null = null;
  return () => (p ??= load().catch(e => { p = null; throw e; }));
}

/** Colors from the app's own tokens, read at render time so light and dark both match. */
export function themeTokens(): Record<string, string> {
  const fallback = { bg: '#000000', soft: '#171818', sunk: '#1e1f1f', ink: '#f4f4f6', ink2: '#ceced6', ink3: '#aaaab7', line: '#353540', strong: '#767686', accent: '#4fb3bb', accentSoft: '#15302f' };
  if (typeof document === 'undefined' || typeof getComputedStyle !== 'function') return fallback;
  const cs = getComputedStyle(document.documentElement);
  const get = (name: string, f: string) => cs.getPropertyValue(name).trim() || f;
  return {
    bg: get('--bg', fallback.bg), soft: get('--bg-soft', fallback.soft), sunk: get('--bg-sunk', fallback.sunk),
    ink: get('--ink', fallback.ink), ink2: get('--ink-2', fallback.ink2), ink3: get('--ink-3', fallback.ink3),
    line: get('--line', fallback.line), strong: get('--line-strong', fallback.strong),
    accent: get('--accent', fallback.accent), accentSoft: get('--accent-soft', fallback.accentSoft),
  };
}

/** Mermaid fonts must exist both on the page and inside an <img>, so use the system face. */
export const DIAGRAM_FONT = '-apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif';

export function mermaidConfig(t = themeTokens()): MermaidConfig {
  return {
    startOnLoad: false,
    // strict: no click handlers, no scripts, labels are escaped text.
    securityLevel: 'strict',
    htmlLabels: false,
    maxTextSize: 12_000,
    maxEdges: 300,
    theme: 'base',
    fontFamily: DIAGRAM_FONT,
    flowchart: { htmlLabels: false, curve: 'basis', padding: 12, nodeSpacing: 36, rankSpacing: 44, useMaxWidth: true },
    sequence: { useMaxWidth: true, mirrorActors: false, actorFontSize: 13, messageFontSize: 13, noteFontSize: 12, actorFontWeight: 600, width: 100, height: 38, actorMargin: 36, boxMargin: 8, messageMargin: 32 },
    gantt: { useMaxWidth: true },
    timeline: { useMaxWidth: true },
    mindmap: { useMaxWidth: true },
    themeVariables: {
      darkMode: isDark(t.bg),
      fontFamily: DIAGRAM_FONT,
      fontSize: '14px',
      background: t.bg,
      primaryColor: t.soft,
      primaryBorderColor: t.strong,
      primaryTextColor: t.ink,
      secondaryColor: t.accentSoft,
      secondaryBorderColor: t.accent,
      secondaryTextColor: t.ink,
      tertiaryColor: t.sunk,
      tertiaryBorderColor: t.line,
      tertiaryTextColor: t.ink,
      lineColor: t.ink3,
      textColor: t.ink,
      mainBkg: t.soft,
      nodeBorder: t.strong,
      clusterBkg: t.sunk,
      clusterBorder: t.line,
      titleColor: t.ink,
      edgeLabelBackground: t.bg,
      noteBkgColor: t.accentSoft,
      noteBorderColor: t.accent,
      noteTextColor: t.ink,
      actorBkg: t.soft,
      actorBorder: t.strong,
      actorTextColor: t.ink,
      actorLineColor: t.line,
      signalColor: t.ink2,
      signalTextColor: t.ink,
      labelBoxBkgColor: t.soft,
      labelBoxBorderColor: t.strong,
      labelTextColor: t.ink,
      loopTextColor: t.ink2,
      activationBkgColor: t.accentSoft,
      activationBorderColor: t.accent,
      sectionBkgColor: t.soft,
      altSectionBkgColor: t.bg,
      sectionBkgColor2: t.sunk,
      taskBkgColor: t.accentSoft,
      taskBorderColor: t.accent,
      taskTextColor: t.ink,
      taskTextLightColor: t.ink,
      taskTextOutsideColor: t.ink,
      activeTaskBkgColor: t.accent,
      activeTaskBorderColor: t.accent,
      doneTaskBkgColor: t.sunk,
      doneTaskBorderColor: t.line,
      critBkgColor: '#b4472f',
      critBorderColor: '#e66767',
      todayLineColor: t.accent,
      gridColor: t.line,
      cScale0: t.accentSoft, cScale1: t.soft, cScale2: t.sunk, cScale3: t.accentSoft, cScale4: t.soft, cScale5: t.sunk,
      cScaleLabel0: t.ink, cScaleLabel1: t.ink, cScaleLabel2: t.ink, cScaleLabel3: t.ink, cScaleLabel4: t.ink, cScaleLabel5: t.ink,
    },
  };
}

function isDark(hex: string): boolean {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex.trim());
  if (!m) return true;
  const n = parseInt(m[1], 16);
  return ((n >> 16) * 0.299 + ((n >> 8) & 255) * 0.587 + (n & 255) * 0.114) < 128;
}

export const loadMermaid = once<Mermaid>(async () => (await import('mermaid')).default);

/** DOMPurify (already shipped inside mermaid's chunk) as a second pass on diagram SVG. */
export const loadPurify = once(async () => (await import('dompurify')).default);

export const loadKatex = once<Katex>(async () => {
  const [mod] = await Promise.all([import('katex'), import('katex/dist/katex.min.css')]);
  return mod.default;
});

/** highlight.js core plus the languages Tug actually writes. Unknown languages stay plain. */
export const loadHighlighter = once<Hljs>(async () => {
  const [core, js, ts, py, bash, json, rust, swift, go, sql, css, xml, yaml, diff, md, shell, java, cpp, c, ruby, php, kotlin, ini] = await Promise.all([
    import('highlight.js/lib/core'),
    import('highlight.js/lib/languages/javascript'), import('highlight.js/lib/languages/typescript'),
    import('highlight.js/lib/languages/python'), import('highlight.js/lib/languages/bash'),
    import('highlight.js/lib/languages/json'), import('highlight.js/lib/languages/rust'),
    import('highlight.js/lib/languages/swift'), import('highlight.js/lib/languages/go'),
    import('highlight.js/lib/languages/sql'), import('highlight.js/lib/languages/css'),
    import('highlight.js/lib/languages/xml'), import('highlight.js/lib/languages/yaml'),
    import('highlight.js/lib/languages/diff'), import('highlight.js/lib/languages/markdown'),
    import('highlight.js/lib/languages/shell'), import('highlight.js/lib/languages/java'),
    import('highlight.js/lib/languages/cpp'), import('highlight.js/lib/languages/c'),
    import('highlight.js/lib/languages/ruby'), import('highlight.js/lib/languages/php'),
    import('highlight.js/lib/languages/kotlin'), import('highlight.js/lib/languages/ini'),
  ]);
  const h = core.default;
  const add = (name: string, mod: { default: Parameters<Hljs['registerLanguage']>[1] }, aliases: string[] = []) => { h.registerLanguage(name, mod.default); if (aliases.length) h.registerAliases(aliases, { languageName: name }); };
  add('javascript', js, ['js', 'jsx', 'mjs', 'cjs']); add('typescript', ts, ['ts', 'tsx']);
  add('python', py, ['py']); add('bash', bash, ['sh', 'zsh']); add('shell', shell, ['console', 'terminal']);
  add('json', json, ['jsonc']); add('rust', rust, ['rs']); add('swift', swift); add('go', go, ['golang']);
  add('sql', sql); add('css', css); add('xml', xml, ['html', 'svg', 'plist']); add('yaml', yaml, ['yml']);
  add('diff', diff, ['patch']); add('markdown', md, ['md']); add('java', java); add('cpp', cpp, ['c++', 'hpp']);
  add('c', c, ['h']); add('ruby', ruby, ['rb']); add('php', php); add('kotlin', kotlin, ['kt']); add('ini', ini, ['toml']);
  return h;
});
