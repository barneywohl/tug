import type { ReactNode } from "react";

/** Review tags render ONLY on the review routes — never in the live first run. */
function isReviewRoute(): boolean {
  if (typeof window === "undefined") return false;
  const h = window.location.hash;
  return h.startsWith("#/w1/") || h.startsWith("#/dev") || h.startsWith("#/w2w5/");
}

/** The Quiet Minute container: one centered column, optional review tag. */
export function Frame({
  tag,
  children,
  toast,
}: {
  tag?: string;
  children: ReactNode;
  toast?: ReactNode;
}) {
  return (
    <div className="window">
      <div className="col">
        {tag && isReviewRoute() ? <div className="tag">{tag}</div> : null}
        {children}
      </div>
      {toast}
    </div>
  );
}
