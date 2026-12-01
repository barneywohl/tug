/**
 * Tiny hash router — no dependency, no modal, deep-linkable for review.
 *
 * Routes:
 *   #/                      -> launch routing decides the first screen
 *   #/w1/<screen>           -> a specific W1 screen (real flow + review index)
 *   #/app/<surface>         -> a nav-shell surface (discover|chat|library|answers|downloads|settings)
 *   #/dev                   -> the W1 screen index (every state, for review/screenshots)
 */
import { useEffect, useState } from "react";

export function useHashRoute(): [string, (to: string) => void] {
  const [route, setRoute] = useState<string>(
    () => window.location.hash.replace(/^#/, "") || "/",
  );
  useEffect(() => {
    const onHash = () =>
      setRoute(window.location.hash.replace(/^#/, "") || "/");
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);
  const navigate = (to: string) => {
    window.location.hash = to;
  };
  return [route, navigate];
}
