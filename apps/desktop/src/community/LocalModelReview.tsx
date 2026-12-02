import { useEffect, useReducer, useRef, useState } from "react";
import { emptyOpenFile, noMatchCopy, openedFilesApi, openFileReducer } from "../lib/open-file";
import { fmtGb } from "../lib/format";

export function LocalModelReview({ paths, onClose, onImported }: {
  paths: string[];
  onClose: () => void;
  onImported: (path: string) => void;
}) {
  const [selected, setSelected] = useState(paths[0]);
  const path = paths.includes(selected) ? selected : paths[0];

  return <section className="page" aria-label="Review model file">
    <h1>Review model file</h1>
    {paths.length > 1 && <label>Opened files <select value={path} onChange={event => setSelected(event.target.value)}>
      {paths.map(file => <option key={file} value={file}>{file}</option>)}
    </select></label>}
    <ModelFile key={path} path={path} onClose={onClose} onImported={onImported} />
  </section>;
}

function ModelFile({ path, onClose, onImported }: {
  path: string;
  onClose: () => void;
  onImported: (path: string) => void;
}) {
  const [state, dispatch] = useReducer(openFileReducer, emptyOpenFile);
  const [attempt, retry] = useState(0);
  const generation = useRef(0);
  const saving = useRef(false);

  useEffect(() => {
    const request = ++generation.current;
    let active = true;
    let unsubscribe = () => {};
    let checkedPath: string | undefined;
    dispatch({ type: "select", path, request });
    void (async () => {
      try {
        const info = await openedFilesApi.info(path);
        if (!active) return;
        dispatch({ type: "info", info, request });
        if (!info.valid) return;
        const stop = await openedFilesApi.onProgress(progress => {
          if (active && progress.path === info.path) dispatch({ type: "progress", percent: progress.percent, request });
        });
        if (!active) { stop(); return; }
        unsubscribe = stop;
        checkedPath = info.path;
        const result = await openedFilesApi.checkLocal(info.path);
        if (active) dispatch({ type: "checked", result, request });
      } catch (error) {
        if (active) dispatch({ type: "error", error: String(error), request });
      } finally {
        checkedPath = undefined;
        unsubscribe();
        unsubscribe = () => {};
      }
    })();
    return () => {
      active = false;
      ++generation.current;
      unsubscribe();
      unsubscribe = () => {};
      if (checkedPath) void openedFilesApi.cancel(checkedPath).catch(() => {});
    };
  }, [path, attempt]);

  const addModel = async () => {
    if (saving.current || state.phase !== "ready" || !state.result) return;
    saving.current = true;
    const request = state.request;
    dispatch({ type: "saving", request });
    try {
      await openedFilesApi.import(state.result.file.path, false);
      if (generation.current === request) onImported(path);
    } catch (error) {
      if (generation.current === request) dispatch({ type: "error", error: String(error), request });
    } finally {
      saving.current = false;
    }
  };

  const match = state.result?.catalogMatch;
  return <>
    {state.info && <>
      <h2>{state.info.name}</h2>
      <p>{fmtGb(state.info.sizeBytes)}</p>
    </>}
    {state.phase === "loading" && <p role="status">Reading the file…</p>}
    {state.phase === "invalid" && <p role="alert">This file isn’t a GGUF model.</p>}
    {state.phase === "checking" && <p role="status">Checking the file… {state.percent}%</p>}
    {state.result && <>
      <details><summary>SHA-256</summary><p className="mono">{state.result.sha256}</p></details>
      {match?.kind === "matched" && <p>Matches a catalog file. License label: {match.licenseLabel || "unknown"}.</p>}
      {match?.kind === "mismatched" && <p>This file does not match the catalog’s copy.</p>}
      {match?.kind === "none" && <p>{noMatchCopy[match.reason]}</p>}
    </>}
    {state.phase === "saving" && <p role="status">Adding the model to your Library…</p>}
    {state.phase === "error" && <p role="alert">{state.error}</p>}
    <div className="actions">
      <button className="btn" type="button" disabled={state.phase !== "ready"} onClick={() => void addModel()}>Import model</button>
      {state.phase === "error" && <button className="btn-quiet" type="button" onClick={() => retry(attempt + 1)}>Check again</button>}
      <button className="btn-quiet" type="button" disabled={state.phase === "saving"} onClick={onClose}>Close</button>
    </div>
  </>;
}
