import { Fragment, type ReactNode } from "react";
import { TugVisualReply as ReplyFormatting, TugVisualReply } from "../just-ask/visuals/TugVisualReply";
import { openFenceTail } from "../just-ask/visuals/segments";
import { parseReplyBlocks } from "./parse-reply-blocks";
import { HbVisual } from "./HbVisual";
import { hasWidgetFence } from '../just-ask/widgets/spec';

export function FormattedReply({ text, renderText = t => t, writing = false }: { text: string; renderText?: (text: string) => ReactNode; writing?: boolean }) {
  // The entire reply uses one parser so block identities survive streaming and history restore.
  // A widget answer never hands model HTML to the older rich visual sandbox.
  if (hasWidgetFence(text)) return <TugVisualReply text={text} writing={writing} renderText={renderText}/>;
  // While a reply streams, a fence that has not closed is held or grown, never drawn half written.
  const open = writing ? openFenceTail(text) : null;
  if (open && /^\s*```(?:visual|hb-visual)\b/i.test(open.tail)) return <Fragment>{open.head.trim() ? <FormattedReply text={open.head} renderText={renderText}/> : null}<div role="status">Building your preview...</div></Fragment>;
  if (open) return <Fragment>{open.head.trim() ? <FormattedReply text={open.head} renderText={renderText}/> : null}<TugVisualReply text={open.tail} partial writing renderText={renderText}/></Fragment>;
  const blocks = parseReplyBlocks(text);
  if (blocks.length === 1 && blocks[0].kind === "text") {
    return <ReplyFormatting text={text} renderText={renderText} />;
  }
  return (
    <Fragment>
      {blocks.map((block, index) => {
        if (block.kind === "text") {
          if (!block.text.trim()) return null;
          return <ReplyFormatting key={index} text={block.text} renderText={renderText} />;
        }
        if (block.kind === "code") {
          const fence = block.language ? block.language : "";
          return <ReplyFormatting key={index} text={`\`\`\`${fence}\n${block.code}\n\`\`\``} renderText={renderText} />;
        }
        if (block.kind === "visual") return <pre key={index}>{block.code}</pre>;
        if (block.kind === "hb-visual") return <HbVisual key={index} payload={block.payload} raw={block.raw} />;
        return null;
      })}
    </Fragment>
  );
}
