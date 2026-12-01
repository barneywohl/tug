import { AnswerFooter } from "../app-basics/AnswerFooter";
import { readChatReceipt } from "../app-basics/chat-receipts";
import { CitedText } from "../file-chat/CitedText";
import type { Citation } from "../file-chat/api";
import type { ChatMessage } from "../lib/api";
import { W3 } from "../lib/locks-w3w4";
import { splitReasoning } from "./reasoning";
import { FormattedReply } from "../visuals/FormattedReply";

/** One display/export interpretation for both live tokens and restored replies. */
export function AssistantReply({ message, expanded, onToggle, onRetry, retryDisabled, onOpenSource }: {
  message: ChatMessage;
  expanded: boolean;
  onToggle: () => void;
  onRetry: () => void;
  retryDisabled: boolean;
  onOpenSource?: (citation: Citation) => void;
}) {
  const streaming = !message.complete && !message.stopped;
  const reply = splitReasoning(message.text, streaming);
  return <>
    {reply.hasThinking ? (
      <div className="thinking">
        <button className="link" aria-expanded={expanded} onClick={onToggle}>
          {expanded ? W3.HIDE_THINKING : streaming && reply.pending ? W3.THINKING : W3.SHOW_THINKING}
        </button>
        {expanded && reply.thinking ? <p className="thinking-text">{reply.thinking}</p> : null}
      </div>
    ) : null}
    {reply.answer ? <div className={message.complete ? "msg-ai" : "msg-ai partial"}>{message.citations?.length && onOpenSource ? <CitedText text={reply.answer} citations={message.citations} onOpen={onOpenSource} /> : <FormattedReply text={reply.answer} writing={streaming} />}</div> : null}
    {reply.hasThinking && !reply.answer && !streaming ? <p className="quiet thinking-only">{W3.THINKING_ONLY}</p> : null}
    {message.citations?.length && onOpenSource && !streaming ? <>
      {reply.answer && !message.citations.some(c => reply.answer.includes(`[${c.number}]`)) ? <p className="file-citation-note">The model did not cite its answer. Check the retrieved passages below.</p> : null}
      <ul className="file-sources" aria-label="Retrieved passages">{message.citations.map(c => <li key={c.number}><button onClick={() => onOpenSource(c)}>[{c.number}] {c.name}<small>{c.location}</small></button></li>)}</ul>
    </> : null}
    {message.stopped ? (
      <div className="status-line">
        <span>{message.lengthLimited ? "Stopped at the length limit. This answer is incomplete." : "Stopped here. Try again starts the answer over."}</span>
        {!retryDisabled ? <button className="link" onClick={onRetry}>{message.lengthLimited ? "Continue" : W3.L08_ACTION}</button> : null}
      </div>
    ) : null}
    {!streaming && reply.answer && <AnswerFooter receipt={message.receipt || readChatReceipt(message.id) || { who: message.modelName || "Local model", where: "local", cost: "free" }} />}
    {message.complete ? (
      <div className="quiet-row">
        <button onClick={() => navigator.clipboard?.writeText(reply.answer)}>{W3.L09_COPY}</button>
        <span>·</span>
        <button onClick={onRetry} disabled={retryDisabled}>{W3.L09_TRY}</button>
      </div>
    ) : null}
  </>;
}
