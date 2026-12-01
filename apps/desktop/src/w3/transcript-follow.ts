/** Follow recovery actions on failure, otherwise the latest message text. */
export function transcriptFollowTop(root: HTMLElement, messageId: string | null): number {
  const max = Math.max(0, root.scrollHeight - root.clientHeight);
  const recovery = root.querySelector<HTMLElement>("[data-chat-recovery]");
  if (recovery) {
    const bottom = recovery.getBoundingClientRect().bottom - root.getBoundingClientRect().top + root.scrollTop;
    return Math.max(0, Math.min(max, bottom + 20 - root.clientHeight));
  }
  const row = Array.from(root.querySelectorAll<HTMLElement>("[data-chat-message-id]"))
    .find(element => element.dataset.chatMessageId === messageId);
  // A virtualized tail may need one bottom scroll before its row is mounted.
  if (!row) return max;
  const answer = row.querySelector<HTMLElement>(".msg-ai") ?? row;
  const bottom = answer.getBoundingClientRect().bottom - root.getBoundingClientRect().top + root.scrollTop;
  return Math.max(0, Math.min(max, bottom + 20 - root.clientHeight));
}

export function nearTranscriptTail(root: HTMLElement, messageId: string | null): boolean {
  return Math.abs(root.scrollTop - transcriptFollowTop(root, messageId)) < 48;
}
