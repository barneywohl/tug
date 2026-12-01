const TAGS = ["<think>", "</think>", "<thinking>", "</thinking>", "<reasoning>", "</reasoning>"];

export type SplitReply = {
  answer: string;
  thinking: string;
  hasThinking: boolean;
  pending: boolean;
};

/** Parse the accumulated raw reply, leaving storage and token boundaries alone. */
export function splitReasoning(raw: string, streaming = false): SplitReply {
  // Preserve storage verbatim; project native Gemma channels only for display/export.
  const nativeTail = raw.slice(raw.lastIndexOf("<"));
  const nativeMarkers = ["<|channel>thought\n", "<channel|>"];
  if (streaming && nativeTail.startsWith("<") && nativeMarkers.some(tag => tag.startsWith(nativeTail) && tag !== nativeTail)) raw = raw.slice(0, -nativeTail.length);
  raw = raw.replace(/<\|channel>thought\n?/g, "<think>").replace(/<channel\|>/g, "</think>");
  const tailStart = raw.lastIndexOf("<");
  const tail = raw.slice(tailStart).toLowerCase();
  const partial = tailStart >= 0 && TAGS.some((tag) => tag.startsWith(tail) && tag !== tail);
  // Hold a possible tag until the next token disambiguates it. Ordinary text
  // (including literal angle brackets) is otherwise returned byte-for-byte.
  const text = streaming && partial ? raw.slice(0, tailStart) : raw;
  const tags = [...text.matchAll(/<\/?(think|thinking|reasoning)>/gi)];
  if (!tags.length) {
    if (streaming && partial && tail.startsWith("</")) {
      return { answer: "", thinking: text.trim(), hasThinking: true, pending: true };
    }
    return { answer: text, thinking: "", hasThinking: streaming && partial, pending: streaming && partial };
  }

  // Some chat templates already opened the thinking block before generation.
  const preOpened = tags[0][0].startsWith("</");
  let depth = preOpened ? 1 : 0;
  let cursor = 0;
  let answer = "";
  const blocks: string[] = preOpened ? [""] : [];
  for (const tag of tags) {
    const span = text.slice(cursor, tag.index);
    if (depth) blocks[blocks.length - 1] += span;
    else answer += span;
    if (tag[0].startsWith("</")) depth = Math.max(0, depth - 1);
    else {
      if (!depth) blocks.push("");
      depth++;
    }
    cursor = tag.index! + tag[0].length;
  }
  // Even a stopped reply must not expose an unfinished closing tag.
  const end = partial && depth ? raw.slice(cursor, tailStart) : text.slice(cursor);
  if (depth) blocks[blocks.length - 1] += end;
  else answer += end;
  const thinking = blocks.map((block) => block.trim()).filter(Boolean).join("\n\n");
  return {
    answer: answer.trim(),
    thinking,
    hasThinking: streaming || thinking.length > 0,
    pending: depth > 0 || (streaming && partial && !tail.startsWith("</")),
  };
}
