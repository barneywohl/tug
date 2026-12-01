export type TextBlock = { kind: "text"; text: string };
export type CodeBlock = { kind: "code"; language: string; code: string };
export type VisualBlock = { kind: "visual"; code: string };
export type HbVisualBlock = { kind: "hb-visual"; payload: unknown; raw: string };
export type ReplyBlock = TextBlock | CodeBlock | VisualBlock | HbVisualBlock;

export function parseReplyBlocks(text: string): ReplyBlock[] {
  const lines = text.split("\n");
  const blocks: ReplyBlock[] = [];
  let paragraph: string[] = [];
  function flush() {
    if (paragraph.length) blocks.push({ kind: "text", text: paragraph.join("\n") });
    paragraph = [];
  }
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*```/.test(line)) {
      flush();
      const language = line.trim().slice(3).trim().toLowerCase();
      const code: string[] = [];
      while (++i < lines.length && !/^\s*```/.test(lines[i])) code.push(lines[i]);
      const joined = code.join("\n");
      if (language === "visual") blocks.push({ kind: "visual", code: joined });
      else if (language === "hb-visual") {
        let payload: unknown = null;
        try { payload = JSON.parse(joined); } catch { payload = null; }
        blocks.push({ kind: "hb-visual", payload, raw: joined });
      } else blocks.push({ kind: "code", language, code: joined });
    } else paragraph.push(line);
  }
  flush();
  return blocks.filter(block => block.kind !== "text" || block.text.trim().length > 0);
}
