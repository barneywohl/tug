import { useEffect, useState, type ReactNode } from "react";
/** Remember a hint after dismissal or four seconds visible. */
export function FeatureHint({ id, children }: { id: string; children: ReactNode }) {
  const key = "hb:feature-hint:v1:" + id;
  const [show, setShow] = useState(() => { try { return localStorage.getItem(key) !== "seen"; } catch { return true; } });
  const remember = () => { try { localStorage.setItem(key, "seen"); } catch { /* The hint remains dismissible. */ } };
  useEffect(() => {
    if (!show) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const visible = () => { clearTimeout(timer); if (!document.hidden) timer = setTimeout(remember, 4000); };
    visible(); document.addEventListener("visibilitychange", visible);
    return () => { clearTimeout(timer); document.removeEventListener("visibilitychange", visible); };
  }, [key, show]);
  if (!show) return null;
  return <p className="quiet" role="note">{children} <button type="button" className="btn-quiet" aria-label="Dismiss hint" onClick={() => { remember(); setShow(false); }}>Got it</button></p>;
}
