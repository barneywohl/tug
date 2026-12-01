/** Native draft writes are coalesced, and issued in order for each model. */
export function createChatDraftWriter(write: (modelId: string, text: string) => Promise<unknown>) {
  const pending = new Map<string, string>();
  const writing = new Map<string, Promise<unknown>>();
  let idle: ReturnType<typeof setTimeout> | undefined;
  let deadline: ReturnType<typeof setTimeout> | undefined;
  function issue(id: string, text: string) {
    const previous = writing.get(id);
    const next = previous ? previous.catch(() => {}).then(() => write(id, text)) : write(id, text);
    writing.set(id, next);
    void next.finally(() => { if (writing.get(id) === next) writing.delete(id); }).catch(() => {});
    return next;
  }
  function flush() {
    clearTimeout(idle); clearTimeout(deadline); idle = undefined; deadline = undefined;
    for (const [id, text] of pending) {
      // Keep exit flush synchronous up to issuing the native command.
      issue(id, text);
    }
    pending.clear();
    // An unavailable model must not release another model's write barrier.
    return Promise.allSettled([...writing.values()]);
  }
  return {
    queue(id: string, text: string) {
      pending.set(id, text);
      clearTimeout(idle);
      idle = setTimeout(() => { void flush().catch(() => {}); }, 300);
      deadline ??= setTimeout(() => { void flush().catch(() => {}); }, 1500);
    },
    flush,
    persist(id: string, text: string) { void flush(); return issue(id, text); },
  };
}
