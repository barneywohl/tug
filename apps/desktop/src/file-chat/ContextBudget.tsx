import { useEffect, useState } from "react";
import type { Chat } from "../lib/api";
import { fileApi, type FileBudget, type FileSummary } from "./api";
import { referencedFiles } from "../w3/composerActions";

export function estimateTokens(text: string) { return Math.ceil(new TextEncoder().encode(text).length / 3); }
export function ContextBudget({ chat, draft, documents, capacity = 4096, fixture = false, editMessageId }: {
  chat: Chat | null; draft: string; documents: FileSummary[]; capacity?: number; fixture?: boolean; editMessageId?: string;
}) {
  const [native, setNative] = useState<FileBudget | null>(null);
  useEffect(() => {
    setNative(null);
    if (!chat || fixture) return;
    let current = true;
    const timer = window.setTimeout(() => {
      void fileApi.budget(chat.id, draft, capacity, editMessageId).then(b => { if (current) setNative(b); }).catch(() => {});
    }, 250);
    return () => { current = false; window.clearTimeout(timer); };
  }, [chat, draft, documents, capacity, fixture, editMessageId]);
  const editIndex = editMessageId ? chat?.messages.findIndex(m => m.id === editMessageId && m.role === "user") ?? -1 : -1;
  const historyMessages = editIndex >= 0 ? chat?.messages.slice(0, editIndex) : chat?.messages;
  const history = estimateTokens(`${chat?.systemPrompt ?? ""}\n${historyMessages?.filter(m => m.complete || m.role === "user").map(m => m.text).join("\n") ?? ""}`);
  const selected = referencedFiles(draft, documents);
  const attachments = selected.reduce((n, d) => n + (d.tokenEstimate ?? 0), 0);
  const imageTokens = selected.filter(d => d.image).reduce((n, d) => n + (d.tokenEstimate ?? 0), 0);
  const reserved = native?.reserved ?? 1024;
  const limit = native?.capacity ?? capacity;
  const input = native ? native.historyTokens + native.draftTokens : history + estimateTokens(draft);
  const passageBudget = Math.max(0, limit - reserved - input - imageTokens);
  const textTokens = Math.max(0, (native?.attachmentTokens ?? attachments) - imageTokens);
  const used = input + imageTokens + Math.min(textTokens, passageBudget);
  const retrieval = native?.strategy === "retrieval" || textTokens > passageBudget;
  // fable-app-walk P3-20: a token counter is noise until the chat is nearly full.
  if (!fixture && !retrieval && used + reserved < limit * 0.8) return null;
  return <div className="attachment-budget" aria-label="Context budget">
    <details><summary>Estimated context <strong>{used.toLocaleString()} / {limit.toLocaleString()} tokens</strong></summary>
      <div>{reserved.toLocaleString()} reserved for reply and instructions</div>
      <meter min={0} max={limit} value={Math.min(used + reserved, limit)} aria-label="Estimated context including reply reserve" />
      {retrieval ? <span>Large files: relevant passages will be selected locally.</span> : null}
    </details>
    {input + reserved + imageTokens > limit ? <span role="status">Context is full. Start a new chat or remove attachments before sending.</span> : null}
  </div>;
}
