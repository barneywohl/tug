import { memo, useEffect, useState, type ReactNode } from "react";
import type { ChatMessage } from "../../lib/api";
import { visibleMessageSlice, VIRTUALIZE_MIN_ROWS } from "./transcript-window";

export const VirtualizedTranscript = memo(function VirtualizedTranscript({
  messages,
  scrollRoot,
  renderMessage,
}: {
  messages: ChatMessage[];
  scrollRoot: HTMLElement | null;
  renderMessage: (m: ChatMessage) => ReactNode;
}) {
  const [slice, setSlice] = useState(() => visibleMessageSlice(messages.length, 0, 600));

  useEffect(() => {
    if (messages.length <= VIRTUALIZE_MIN_ROWS) {
      setSlice(visibleMessageSlice(messages.length, 0, 600));
      return;
    }
    const root = scrollRoot;
    if (!root) return;
    const update = () => {
      const next = visibleMessageSlice(messages.length, root.scrollTop, root.clientHeight);
      setSlice(previous => previous.start === next.start && previous.end === next.end && previous.topSpacer === next.topSpacer && previous.bottomSpacer === next.bottomSpacer ? previous : next);
    };
    update();
    root.addEventListener("scroll", update, { passive: true });
    const ro = new ResizeObserver(update);
    ro.observe(root);
    return () => {
      root.removeEventListener("scroll", update);
      ro.disconnect();
    };
  }, [messages.length, scrollRoot]);

  if (messages.length <= VIRTUALIZE_MIN_ROWS) {
    return <>{messages.map((m) => renderMessage(m))}</>;
  }

  const visible = messages.slice(slice.start, slice.end);
  return (
    <>
      {slice.topSpacer > 0 ? <div className="v-spacer" style={{ height: slice.topSpacer }} aria-hidden="true" /> : null}
      {visible.map((m) => renderMessage(m))}
      {slice.bottomSpacer > 0 ? <div className="v-spacer" style={{ height: slice.bottomSpacer }} aria-hidden="true" /> : null}
    </>
  );
});
