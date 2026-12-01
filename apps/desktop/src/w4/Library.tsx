import { uxPolishOn } from "../ux-polish/flag";
import { friendlyModelName } from "../lib/friendly-name";
import { ModelIdentity } from "../components/ModelIdentity";
/**
 * W4 Library — two shelves + Recently deleted (frames lib_full / lib_rd / lib_empty).
 *
 * Bindings (APP_LOCKS §4, handoff §4.4):
 * - header LIB-A1/A2; meter `{used} of {total}` measured at render, never cached;
 * - shelves `Saved models` then `Saved answers`, never reordered;
 * - NO undo anywhere on this surface — the honest net is Recently deleted
 *   (`Put back` + quiet `Delete forever`, confirmed before removal, never expires);
 * - answer cards render LIB-A7 from the record alone; `Open →` is read-only;
 * - sizes: unmeasurable → the [KEPT] unknown-size line, Chat unaffected;
 * - C-B3 rename: display-only, file untouched.
 */
import { memo, useEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { FocusedDialog } from "../a11y/FocusedDialog";
import { useCommittedCallback } from "../lib/use-committed-callback";
import { api, formatBytes, formatDate, formatSavedAt, snippet140, type AnswerRecord, type LibraryView, type MeasuredModel } from "../lib/api";
import { W4 } from "../lib/locks-w3w4";
import { FileLabels } from "../lib/LabelLines";
import { importCheckLine } from "../lib/importCheck";
import { splitReasoning } from "../w3/reasoning";
import { isLibraryChatCandidate, nonChatModel } from "../lib/chat-model";
import { SIMPLE_COPY, modelStatus } from "../lib/simple-app";
import { useJobs } from "../w2/DownloadsSurface";
import { useSavedModels, toggleSavedModel } from '../lib/saved-models';
import { catalogStore } from '../lib/catalog-store';
import { StatusLine } from "../simple/StatusLine";
import { JobList } from './Downloads';
import { Rail } from '../w2/Rail';
import { useHashRoute } from '../lib/router';
import { openedFilesApi } from "../lib/open-file";
import { onMac } from "../lib/platform-word";
import { announceTugModelChange, readTugLocalModel, saveTugLocalModel } from "../conductor/tug-model";

/** After a model is deleted (soft or forever), pickers must stop offering it to Tug. */
export function forgetDeletedTugModel(id: string) {
  if (readTugLocalModel()?.modelId === id) saveTugLocalModel(null);
  // Review r1 P1: the starter Tug adopted is not a saved choice; announce every delete so the session drops a gone engine.
  else announceTugModelChange();
}
/** Native error codes from Stop and delete, in plain words. */
export function stopError(e: unknown): string {
  const msg = e instanceof Error ? e.message : String(e);
  if (msg.includes("unload_timeout")) return W4.STOP_TIMEOUT;
  if (msg.includes("model_loaded")) return W4.RD_STOP_FIRST;
  return msg;
}


type Load = { kind: "loading" } | { kind: "ready"; view: LibraryView } | { kind: "error"; bytesOnDisk: boolean };

export function Library({
  onChat,
  onBrowse,
  onOpenAnswer,
  onRoute,
  initial,
  reviewTag,
  fixtureRunningId,
  fixtureConfirmId,
  fixtureJobs,
  os = "macos",
  simple = false,
  initialTab = "downloaded",
  top = null,
}: {
  /** HB_SIMPLE_APP: this list IS "My models" (downloads merged in via `top`). */
  simple?: boolean;
  initialTab?: string;
  os?: string;
  fixtureJobs?: import("../lib/bridge").Job[];
  /** Simple mode: in-progress downloads, rendered above the saved models. */
  top?: ReactNode;
  onChat: (modelId: string) => void;
  onBrowse: () => void;
  onOpenAnswer: (a: AnswerRecord) => void;
  onRoute?: (route: string) => void;
  /** Review fixtures (dev index) bypass the store. */
  initial?: Load;
  reviewTag?: string;
  /** Review only: pretend this model id is the one the engine is running. */
  fixtureRunningId?: string | null;
  /** Review only: open the DA-14 confirmation on this row. */
  fixtureConfirmId?: string | null;
}) {
  const [state, setState] = useState<Load>(initial ?? { kind: "loading" });
  const saved = useSavedModels();
  const [jobs] = useJobs(fixtureJobs ?? (initial ? [] : undefined));
  // Imports have their own optional fingerprint check. No transfer is missing.
  const pendingJobs = jobs.filter(j => j.managed !== false && j.state !== 'ready');
  const completedFiles = jobs.filter(j => j.managed !== false && j.state === 'ready' && !j.libraryModelId);
  const [selectedJobId, setSelectedJobId] = useState<string | null>(() => {
    try { const id = sessionStorage.getItem('hb:library-job'); sessionStorage.removeItem('hb:library-job'); return id; } catch { return null; }
  });
  const [, navigate] = useHashRoute();
  const route = onRoute ?? navigate;
  const [tab, setTab] = useState(["downloaded", "downloading", "saved"].includes(initialTab) ? initialTab : "downloaded");
  const choseTab = useRef(false);
  const surfacedPending = useRef(false);
  useEffect(() => {
    // The first snapshot may arrive after Library. Surface saved work once;
    // subsequent job events must not pull someone away from a chosen shelf.
    if (!choseTab.current && !surfacedPending.current && pendingJobs.length > 0) {
      surfacedPending.current = true;
      setTab('downloading');
    }
  }, [pendingJobs.length]);
  const [saveError, setSaveError] = useState(false);
  const tabs = <div className="library-tabs" role="group" aria-label="Library categories">{[['downloaded', `Downloaded · ${state.kind === 'ready' ? state.view.models.length + completedFiles.length : 0}`], ['downloading', `Downloading · ${pendingJobs.length}`], ['saved', `Saved · ${saved.length}`]].map(([id, label]) => <button key={id} className="chip" aria-pressed={tab === id} onClick={() => { choseTab.current = true; setTab(id); }}>{label}</button>)}</div>;
  const savedList = <section aria-label="Saved for later" className="saved-models">{saveError ? <p role="alert">Couldn’t update saved models. Try again.</p> : null}{saved.length ? saved.map(program => <article className="row-card" key={program.id}><div className="saved-model-identity"><ModelIdentity model={program}/><div><h3>{program.name}</h3><p className="quiet">{program.repo}</p></div></div><span className="badge">Saved for later</span><div className="actions"><button className="btn sm" onClick={() => { catalogStore.rememberProgram(program); route(`/app/discover/${encodeURIComponent(program.id)}`); }}>Download</button><button className="btn-quiet" onClick={() => { setSaveError(!toggleSavedModel(program)); }}>Unsave</button></div></article>) : <div className="empty"><h2>Nothing saved yet</h2><p>Save models from Discover to find them here later.</p><button className="btn" onClick={onBrowse}>Browse models</button></div>}</section>;
  const [renaming, setRenaming] = useState<string | null>(null);
  const [importPending, setImportPending] = useState(false);
  const importPendingRef = useRef(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [openAnswer, setOpenAnswer] = useState<AnswerRecord | null>(null);
  const live = !initial;
  const [lastChat, setLastChat] = useState<{modelId: string; modelName: string} | null>(null);
  useEffect(() => {
    if (!live) return;
    let active = true;
    void api.chatsGet().then(view => {
      const chat = view.chats.find(chat => chat.id === view.session.lastChatId);
      if (active && chat && chat.messages.length) setLastChat({modelId: chat.modelId, modelName: chat.modelName});
    }).catch(() => {});
    return () => { active = false; };
  }, [live]);
  // DA-14 binding: the engine runtime is the ONE truth of which model is running.
  const [runningLive, setRunningId] = useState<string | null>(null);
  const runningId = fixtureRunningId !== undefined ? fixtureRunningId : runningLive;
  const [confirmation, setConfirmation] = useState<{ id: string; kind: "stop" | "forever" } | null>(
    fixtureConfirmId ? { id: fixtureConfirmId, kind: "stop" } : null
  );
  const deleteOpener = useRef<HTMLElement | null>(null);
  const deleting = useRef(false);
  const [deletePending, setDeletePending] = useState(false);
  const askToDelete = (id: string, kind: NonNullable<typeof confirmation>["kind"], opener: HTMLElement) => {
    if (deleting.current) return;
    deleteOpener.current = opener;
    setConfirmation({ id, kind });
  };
  const closeConfirmation = () => { if (!deleting.current) setConfirmation(null); };
  const readRunning = () =>
    api
      .engineStatus()
      .then((st) => setRunningId(st.state === "ready" || st.state === "generating" || st.state === "loading" ? st.modelId : null))
      .catch(() => setRunningId(null));
  useEffect(() => {
    if (!live) return;
    void readRunning();
    let un: (() => void) | undefined;
    let alive = true;
    api.onEngineEvent(() => void readRunning()).then((u) => { if (alive) un = u; else u(); });
    return () => { alive = false; un?.(); };
  }, [live]);
  // Stop waits for the native unload (engine_unload acks after the model is released).
  const [stopping, setStopping] = useState(false);
  const stopModel = async (): Promise<boolean> => {
    setStopping(true);
    try { await api.engineUnload(); setImportError(null); return true; }
    catch (e) { setImportError(stopError(e)); return false; }
    finally { setStopping(false); void readRunning(); }
  };
  // Delete forever errors stay beside their Recently deleted row, with a way forward.
  const [rdError, setRdError] = useState<{ id: string; text: string } | null>(null);
  const deleteForever = async (id: string) => {
    setRdError(null);
    try {
      const view = await api.libraryDeleteForever(id);
      forgetDeletedTugModel(id);
      ++refreshVersion.current;
      setState({ kind: "ready", view });
    } catch (e) {
      setRdError({ id, text: stopError(e) });
    } finally { void readRunning(); }
  };

  const seenReadyJobs = useRef(new Set<string>());
  const refreshVersion = useRef(0);
  const refresh = async () => {
    const version = ++refreshVersion.current;
    try {
      const view = await api.libraryGet();
      if (version === refreshVersion.current) setState({ kind: "ready", view });
    } catch (e) {
      const msg = String(e);
      if (version === refreshVersion.current) setState({ kind: "error", bytesOnDisk: /bytes_on_disk=true/.test(msg) });
    }
  };

  useEffect(() => {
    if (!live) return;
    const ready = jobs.filter(job => job.state === "ready" && job.libraryModelId).map(job => `${job.id}:${job.libraryModelId}`);
    const changed = ready.some(key => !seenReadyJobs.current.has(key));
    ready.forEach(key => seenReadyJobs.current.add(key));
    if (changed) void refresh();
  }, [jobs, live]);

  useEffect(() => {
    if (!live) return;
    void refresh();
    // L9 door: files the user already has, via native drag-drop (paths only).
    let un: (() => void) | undefined;
    let alive = true;
    api.onFileDrop(async (paths) => {
      const supported = paths.filter(x => /\.gguf$/i.test(x));
      if (supported.length !== paths.length) setImportError('Choose a model file (.gguf). Other file types were not imported.');
      if (!supported.length) return;
      if (importPendingRef.current) { setImportError('A file is already being checked. Wait for it to finish.'); return; }
      importPendingRef.current = true; setImportPending(true);
      try {
        for (const p of supported) {
          try { const view = await api.libraryImportFile(p); ++refreshVersion.current; setState({ kind: 'ready', view }); }
          catch (error) { setImportError(error instanceof Error ? error.message : String(error)); }
        }
      } finally { importPendingRef.current = false; setImportPending(false); }
    }).then((u) => { if (alive) un = u; else u(); });
    return () => { alive = false; un?.(); };
  }, [live]);

  const act = (f: () => Promise<LibraryView>) => async () => {
    try {
      const view = await f();
      ++refreshVersion.current;
      setState({ kind: "ready", view });
    } catch (e) {
      if (String(e).includes("model_loaded") || String(e).includes("unload_timeout")) {
        setImportError(stopError(e));
        return;
      }
      setImportError(e instanceof Error ? e.message : String(e));
      await refresh();
    }
  };
  const modelAction = useCommittedCallback((operation: () => Promise<LibraryView>) => act(operation)());
  const chooseFile = async () => {
    if (importPendingRef.current) return;
    importPendingRef.current = true;
    setImportPending(true); setImportError(null);
    try { await openedFilesApi.pick(); }
    catch (e) { setImportError(e instanceof Error ? e.message : String(e)); }
    finally { importPendingRef.current = false; setImportPending(false); }
  };

  const heading = simple ? SIMPLE_COPY.MM_H : "Library";
  const tag = reviewTag ? <div className="dev-tag">{reviewTag}</div> : null;

  if (state.kind === "loading") {
    return (
      <div className="page" aria-busy="true">
        {tag}
        <h1>{heading}</h1>
        <p className="lede" role="status">{W4.LOADING_H}</p>
        <div className="skeleton" />
        <div className="skeleton" />
      </div>
    );
  }

  if (state.kind === "error") {
    return (
      <div className="page">
        {tag}
        <h1>{heading}</h1>
        {top}
        <p className="lede" role="alert">{W4.ERROR_H}</p>
        {/* Reassurance renders ONLY when bytes are confirmed on disk (S5 spec). */}
        {state.bytesOnDisk ? <p className="body">{W4.ERROR_B}</p> : null}
        <button className="btn" onClick={() => void refresh()}>
          {W4.ERROR_ACTION}
        </button>
      </div>
    );
  }

  const { view } = state;
  const confirmedModel = confirmation?.kind === "stop" ? view.models.find(m => m.id === confirmation.id) : undefined;
  const confirmedDeleted = confirmation && confirmation.kind !== "stop" ? view.deleted.find(d => d.item.id === confirmation.id) : undefined;
  const targetName = confirmedModel?.name ?? (confirmedDeleted?.kind === "model" ? confirmedDeleted.item.name : confirmedDeleted?.item.question);
  const runConfirmedDelete = async () => {
    if (!confirmation || (!confirmedModel && !confirmedDeleted) || deleting.current) return;
    const { id, kind } = confirmation;
    deleting.current = true;
    setDeletePending(true);
    try {
      if (kind === "stop") {
        await act(async () => {
          const changed = await api.libraryDelete(id);
          forgetDeletedTugModel(id);
          return changed;
        })();
        void readRunning();
      } else {
        await deleteForever(id);
      }
    } finally {
      deleting.current = false;
      setDeletePending(false);
      setConfirmation(null);
    }
  };

  const selectedJob = jobs.find(job => job.id === selectedJobId);
  if (selectedJob) return <div className="page"><button className="back" onClick={() => { setSelectedJobId(null); if (selectedJob.state === "ready") setTab("downloaded"); }}><svg className="back-chev" width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="m10 4-4 4 4 4" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round"/></svg>Library</button><Rail job={selectedJob} os={os} onOpenLibrary={() => { setSelectedJobId(null); setTab('downloaded'); void refresh(); }} onFreeUp={() => route('/app/settings/downloads')} onStartChatting={onChat} onDeleted={() => { setSelectedJobId(null); void refresh(); }} /></div>;
  const libraryEmpty = !view.models.length && !completedFiles.length;
  // Fable stop item 10: with nothing in it, Library is one card. The storage box, zero-count tabs, drive line
  // and file chooser appear once there is something to manage.
  if (libraryEmpty && !jobs.length && !saved.length && !view.deleted.length && !view.answers.length) return (
    <div className="page redesign-library">
      {tag}
      <div className="library-heading"><h1>{heading}</h1></div>
      <div className="empty library-empty-card">
        <h3>No downloaded models yet</h3>
        <p>Find a model you can run on {onMac() ? "this Mac" : "this computer"}.</p>
        <div className="library-empty-actions"><button className="btn" onClick={onBrowse}>Find a model</button>
        <button className="btn-quiet" disabled={importPending} onClick={() => { void chooseFile(); }}>Add a model file</button></div>
        {importPending ? <p role="status">Checking this file…</p> : null}
        {importError ? <p role="alert">{importError}</p> : null}
      </div>
    </div>
  );
  const usedPct = view.totalBytes > 0 ? Math.min(100, Math.max(0, (view.totalBytes - view.availableBytes) / view.totalBytes) * 100) : 0;

  return (
    <div className="page redesign-library">
      {tag}
      <div className="library-heading"><h1>{heading}</h1><button className="btn" onClick={onBrowse}>Find more models</button></div>
      {simple ? (
        <p className="lede">{SIMPLE_COPY.MM_LEDE}</p>
      ) : (
        <>
          {/* desk-0264: one lede. The other two lines repeated it; the Saved tab explains saved answers. */}
          <p className="lede">{W4.LIB_A1}</p>
        </>
      )}
      {tabs}
      {tab === 'saved' ? <p className="quiet">Chats save automatically. Saved answers are excerpts you choose.</p> : null}
      {tab === 'saved' || (tab === 'downloaded' && saved.length > 0) ? savedList : null}
      {tab === 'downloading' ? top ?? <JobList jobs={pendingJobs} os={os} onOpen={setSelectedJobId} onOpenLibrary={() => { setTab('downloaded'); void refresh(); }} /> : null}
      {tab === 'downloaded' && pendingJobs.length > 0 ? <p role="status"><button className="inline-link" onClick={() => { choseTab.current = true; setTab('downloading'); }}>View {pendingJobs.length} unfinished {pendingJobs.length === 1 ? 'download' : 'downloads'}</button></p> : null}
      {tab === 'downloading' ? <p className="quiet">Downloads, paused work and file checks appear here. Use the action beside a download to continue.</p> : null}
      {tab === 'downloading' && pendingJobs.length === 0 ? <p role="status">No unfinished downloads. <button className="inline-link" onClick={() => { choseTab.current = true; setTab('downloaded'); }}>View downloaded models</button></p> : null}
      {tab === 'downloaded' ? <>
      {lastChat && view.models.some(model => model.id === lastChat.modelId && isLibraryChatCandidate(model) && model.fit.class !== "tooBig") ? (
        <div className="actions"><button className="btn-sm" onClick={() => uxPolishOn() ? route("/app/chat") : onChat(lastChat.modelId)}>Continue last chat</button><span>{uxPolishOn() ? friendlyModelName(lastChat.modelName) : lastChat.modelName}</span></div>
      ) : null}
      {view.totalBytes > 0 ? (
        <>
          {view.models.length > 0 && true ? <><div className="meter" role="img" aria-label={`Library data drive: ${formatBytes(view.availableBytes)} free of ${formatBytes(view.totalBytes)}.`}>
            <span style={{ width: `${usedPct}%` }} />
          </div>
          <p className="meter-line">Models use {formatBytes(view.usedBytes)}, including files stored elsewhere. <button className="inline-link" onClick={() => route('/app/settings/downloads')}>Free up space</button></p></> : null}
          {/* The storage card above already says how much is free; say it once. */}
          {<p className="quiet library-storage-scope">Library data drive: {formatBytes(view.availableBytes)} free of {formatBytes(view.totalBytes)}. Model files may be on other drives.</p>}
        </>
      ) : null}
      {/* An empty Library offers "Add a model file" in its empty state, so the buttons stay clear of the composer. */}
      {libraryEmpty ? null : <><button className="link" disabled={importPending} onClick={() => { void chooseFile(); }}>
        {importPending ? "Opening file chooser…" : "Choose a .gguf model file…"}
      </button>
      <p className="quiet">Drop a .gguf file here to add it without moving it. Tug checks a file before you import or run it.</p></>}
      {importPending ? <p role="status">Checking this file…</p> : null}
      {importError ? <p role="alert">{importError}</p> : null}

      <h2>
        {simple ? 'Downloaded models' : W4.LIB_A4}
        <span className="sort" aria-label={W4.L10_A11Y}>
          {W4.L10}
        </span>
      </h2>
      {libraryEmpty ? <div className="empty"><h3>No downloaded models yet</h3><p>Choose a model in Discover. It will appear here when it’s ready.</p><div className="library-empty-actions"><button className="btn" onClick={onBrowse}>Browse models</button><button className="btn-quiet" disabled={importPending} onClick={() => { void chooseFile(); }}>Add a model file</button></div></div> : null}
      {completedFiles.length ? <JobList jobs={completedFiles} os={os} onOpen={setSelectedJobId} onOpenLibrary={() => {}} /> : null}
      <div className="library-grid">{view.models.map((m) => (
        <LibraryModelRow
          key={m.id}
          m={m}
          renaming={renaming === m.id}
          onRename={setRenaming}
          onChat={onChat}
          onBrowse={onBrowse}
          running={runningId === m.id}
          stopping={stopping}
          onStop={stopModel}
          simple={simple}
          fileCheckJobId={!m.appManaged ? jobs.find(job => job.libraryModelId === m.id)?.id ?? null : null}
          onConfirm={(id, opener) => askToDelete(id, "stop", opener)}
          onReviewFileCheck={setSelectedJobId}
          onAction={modelAction}
        />
      ))}</div>

      </> : null}
      {tab === 'downloaded' ? <>
      <h2>{W4.LIB_A5}</h2>
      {view.answers.length === 0 ? (
        <div className="dashed">{W4.LIB_A6}</div>
      ) : (
        view.answers.map((a) => (
          <div className="row-card" key={a.id}>
            <p className="t">{a.question}</p>
            <p className="snippet">{snippet140(splitReasoning(a.answerText || a.answerSnippet).answer)}</p>
            <p className="m">{W4.LIB_A7_META(a.programName, formatSavedAt(a.savedAt))}</p>
            <div className="actions">
              <button
                className="link strong"
                onClick={() => {
                  setOpenAnswer(a);
                  onOpenAnswer(a);
                }}
              >
                {W4.LIB_A8_OPEN}
              </button>
              <button className="link" onClick={act(() => api.libraryDelete(a.id))}>
                {W4.LIB_A8_DELETE}
              </button>
            </div>
            {openAnswer?.id === a.id ? (
              <div className="b" style={{ marginTop: 12, whiteSpace: "pre-wrap" }}>
                {splitReasoning(a.answerText || a.answerSnippet).answer}
              </div>
            ) : null}
          </div>
        ))
      )}

      {view.deleted.length > 0 ? (
        <>
          <hr className="hr" />
          <h2>{W4.RD_H}</h2>
          <p className="quiet">{W4.RD_INTRO}</p>
          {view.deleted.map((d) => (
            <div className="row-card" key={d.item.id}>
              <p className="t">{d.kind === "model" ? d.item.name : d.item.question}</p>
              <p className="m">
                {d.kind === "model" ? W4.RD_META_MODEL(formatDate(d.deletedAt)) : W4.RD_META_ANSWER(formatDate(d.deletedAt))}
              </p>
              <div className="actions">
                <button className="link strong" onClick={act(() => api.libraryPutBack(d.item.id))}>
                  {W4.RD_PUT_BACK}
                </button>
                <button className="link" onClick={e => askToDelete(d.item.id, "forever", e.currentTarget)}>
                  {W4.RD_FOREVER}
                </button>
              </div>
              {rdError?.id === d.item.id && <p className="b" role="alert">{rdError.text}</p>}
            </div>
          ))}
        </>
      ) : null}
      </> : null}
      {confirmation && targetName !== undefined && createPortal(
        <div className="library-delete-backdrop">
          <FocusedDialog className="library-delete-dialog" role="alertdialog" aria-labelledby="library-delete-title"
            aria-describedby="library-delete-detail" aria-busy={deletePending} onClose={closeConfirmation} returnFocus={deleteOpener}>
            <div className="library-delete-copy">
              <h2 id="library-delete-title">{confirmation.kind === "stop" ? W4.DA14_Q(targetName) : `Delete “${targetName}” forever?`}</h2>
              <p id="library-delete-detail">{confirmation.kind === "stop" ? W4.DA14_B : "This permanently removes the item from Recently deleted. You can’t put it back."}</p>
            </div>
            <div className="actions">
              <button type="button" className="btn-quiet" disabled={deletePending} onClick={closeConfirmation}>Cancel</button>
              <button type="button" className="btn-sm danger" disabled={deletePending} onClick={() => void runConfirmedDelete()}>
                {confirmation.kind === "stop" ? W4.DA14_GO : W4.RD_FOREVER}
              </button>
            </div>
          </FocusedDialog>
        </div>, document.body)}
    </div>
  );
}

const LibraryModelRow = memo(function LibraryModelRow({ m, renaming, running, stopping, onStop, simple, fileCheckJobId, onRename, onChat, onBrowse, onConfirm, onReviewFileCheck, onAction }: {
  m: MeasuredModel; renaming: boolean; running: boolean; stopping: boolean; onStop: () => Promise<boolean>; simple: boolean;
  fileCheckJobId: string | null;
  onRename: (id: string | null) => void; onChat: (id: string) => void; onBrowse: () => void;
  onConfirm: (id: string, opener: HTMLElement) => void; onReviewFileCheck: (id: string) => void; onAction: (operation: () => Promise<LibraryView>) => Promise<void>;
}) {
  return <ModelRowView m={m} renaming={renaming} running={running} stopping={stopping} onStop={() => void onStop()} simple={simple} onRename={() => onRename(m.id)} onChat={() => onChat(m.id)} onBrowse={onBrowse}
    onReviewFileCheck={fileCheckJobId ? () => onReviewFileCheck(fileCheckJobId) : undefined}
    onRenameDone={async name => { onRename(null); if (name !== null && name.trim() && name !== m.name) await onAction(() => api.libraryRename(m.id, name)); }}
    onDelete={e => {
      if (running) onConfirm(m.id, e.currentTarget);
      else void onAction(() => api.libraryDelete(m.id).then(v => { forgetDeletedTugModel(m.id); return v; }));
    }}/>;
});

function ModelRowView({
  m,
  renaming,
  onRename,
  onRenameDone,
  onChat,
  onBrowse,
  onDelete,
  running = false,
  stopping = false,
  onStop,
  simple = false,
  onReviewFileCheck,
}: {
  simple?: boolean;
  m: MeasuredModel;
  renaming: boolean;
  onRename: () => void;
  onRenameDone: (name: string | null) => void;
  onChat: () => void;
  onBrowse: () => void;
  onDelete: (event: MouseEvent<HTMLButtonElement>) => void;
  running?: boolean;
  stopping?: boolean;
  onStop?: () => void;
  onReviewFileCheck?: () => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  const unreadableImport = !m.appManaged && m.sizeBytes === null;
  useEffect(() => {
    if (renaming) ref.current?.focus();
  }, [renaming]);
  return (
    <div className="row-card library-model-row">
      {renaming ? (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            onRenameDone(ref.current?.value ?? null);
          }}
        >
          <label className="label">
            {W4.CB3_LABEL}
            <input ref={ref} className="field" defaultValue={m.name} />
          </label>
          <p className="quiet">{W4.CB3_QUIET}</p>
          <div className="actions">
            <button className="btn-sm" type="submit">
              {W4.CB3_SAVE}
            </button>
            <button className="link" type="button" onClick={() => onRenameDone(null)}>
              {W4.CB3_CANCEL}
            </button>
          </div>
        </form>
      ) : (
        <>
          <h3 className="t">
            {uxPolishOn() ? friendlyModelName(m.name) : m.name}
            {/* Frame desktop-da11: the running row names itself (the switcher's `● Running now`). */}
            {running && !simple ? <span className="running-badge"> · ● Running now</span> : null}
          </h3>
          {simple ? <StatusLine status={unreadableImport && !running ? {word:"Needs you",detail:"The original file is unavailable or can’t be measured. Reconnect its drive or choose the file again before running.",tone:"ask"} : modelStatus(m, { running })} /> : null}
          <p className="m model-storage-scope">{m.appManaged ? "Saved in the app’s models folder" : "Stored in its original folder · added by reference"}</p>
          {m.sizeBytes === null ? (
            <p className="m" role={unreadableImport ? "status" : undefined}>{unreadableImport ? "The original file is unavailable or can’t be measured. Reconnect its drive or choose the file again before running." : W4.SIZE_UNKNOWN}</p>
          ) : (
            <p className="m">{W4.ROW_META(formatBytes(m.sizeBytes), formatDate(m.addedAt))}</p>
          )}
          {/* LABELS (information only): downloaded programs carry theirs; imports carry none. */}
          {m.licenseLabel ? <FileLabels licenseLabel={m.licenseLabel} scanFlagged={m.scanFlagged} /> : null}
          {/* Imports: the honest check state + the SHA-256 computed on this Mac. */}
          {!simple && importCheckLine(m) ? <p className="m import-check">{importCheckLine(m)}</p> : null}
          {!m.appManaged && m.sha256 ? <p className="m mono import-sha">{W4.IMPORT_SHA(m.sha256)}</p> : null}
          {!isLibraryChatCandidate(m) ? <p className="m" role="status">{nonChatModel({task: '', ...m})?.limitation ?? 'No compatible chat setup is registered for this file. Find its model in Discover to see supported tools.'}</p> : null}
          <div className="actions">
            {isLibraryChatCandidate(m) ? <button className="btn-sm" onClick={onChat}>
              {W4.ROW_CHAT}
            </button> : <button className="btn-sm" onClick={onBrowse}>Browse models</button>}
            {running && onStop ? <button className="btn-sm" disabled={stopping} onClick={onStop}>
              {stopping ? W4.ROW_STOPPING : W4.ROW_STOP}
            </button> : null}
            <button className="link" onClick={onRename}>
              {W4.ROW_RENAME}
            </button>
            <button className="link" onClick={onDelete} aria-haspopup={running ? "dialog" : undefined}>
              {W4.ROW_DELETE}{m.appManaged && m.sizeBytes != null ? ` · Frees ${formatBytes(m.sizeBytes)}` : ""}
            </button>
            {onReviewFileCheck ? <button className="link" onClick={onReviewFileCheck}>Review file check</button> : null}
          </div>
        </>
      )}
    </div>
  );
}
