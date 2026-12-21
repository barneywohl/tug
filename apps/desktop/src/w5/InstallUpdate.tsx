import { useEffect, useRef, useState } from "react";
import { api } from "../lib/bridge";

/** Native code rechecks the signed feed and package before replacing any bytes. */
export function InstallUpdate({ version, installed = false, onInstalled, focusRestart = false }: { version: string; installed?: boolean; onInstalled?: (version: string) => void; focusRestart?: boolean }) {
  const [state, setState] = useState<"ready" | "installing" | "installed">(installed ? "installed" : "ready");
  const [deferred, setDeferred] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const [error, setError] = useState<"install" | "restart" | "mac_update_installer" | null>(null);
  const restartRef = useRef<HTMLButtonElement>(null);
  const justInstalled = useRef(focusRestart);
  useEffect(() => { if (state === "installed" && justInstalled.current) restartRef.current?.focus(); }, [state]);
  useEffect(() => {
    let stop: (() => void) | undefined;
    let alive = true;
    api.onUpdateProgress((p) => {
      if (alive) setProgress(p.total ? Math.min(100, Math.floor(p.downloaded * 100 / p.total)) : null);
    }).then((unlisten) => { if (alive) stop = unlisten; else unlisten(); }).catch(() => {});
    return () => { alive = false; stop?.(); };
  }, []);
  const install = async () => {
    setState("installing"); setError(null); setDeferred(false); setProgress(null);
    try {
      const result = await api.updateInstall();
      if (result.kind === "installed") { justInstalled.current = true; setState("installed"); onInstalled?.(result.version); }
      else if (result.kind === "deferred") { setState("ready"); setDeferred(true); }
      else { setState("ready"); setError("install"); }
    } catch (reason) {
      setState("ready");
      setError(reason === "mac_update_installer" ? reason : "install");
    }
  };
  return <div>
    {state === "installed" ? <div role="group" aria-labelledby="update-installed-line">
      <p id="update-installed-line" role="status" aria-live="polite">The update is installed. Restart Hugging Bay when you’re ready.</p>
      {/* update-walk F2: macOS can stop answering accessibility for a running app whose bundle was
          just replaced. Focus lands on Restart, so Return or Space works without a pointer. */}
      <button ref={restartRef} type="button" className="btn" aria-describedby="update-installed-line" onClick={() => { setError(null); api.updateRestart().catch(() => setError("restart")); }}>Restart Hugging Bay</button>
    </div> : <>
      <p className="body">Installing stops running tasks. You can keep working and install later. You choose when to restart.</p>
      <button className="btn" disabled={state === "installing"} onClick={install}>
        {state === "installing" ? "Installing update…" : `Install Hugging Bay ${version}`}
      </button>
      {state === "installing" ? <p role="status">{progress === null ? "Downloading and verifying the update…" : `Downloading update… ${progress}%`}</p> : null}
    </>}
    {deferred && <p role="status">Your work is still running. Install the update when you’re ready.</p>}
    {error ? <p role="alert">{error === "mac_update_installer"
      ? "Your current app is still installed. Download the Mac installer from our website and move the app to Applications."
      : error === "restart" ? "The update is installed, but Hugging Bay couldn’t restart. Try restarting again." : "Couldn’t finish the update. Try again or download it from our website."}</p> : null}
  </div>;
}
