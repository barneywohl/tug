import { ModelIdentity } from "../components/ModelIdentity";
import { hfRepo, looksLikeLink, verifiedRepoTarget } from "./hf-search";
import { useFeatures024, error024 } from "../lib/desktop024";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, modelIdentity, readinessOf, type Job, type Program } from "../lib/bridge";
import { catalogStore } from "../lib/catalog-store";
import { exactFileFit, fitOf } from "../lib/fit";
import { chatCapable, defaultDiscoveryPrograms, discoveryPurpose, filterDiscoveryPrograms, groupDiscoveryPrograms, recommendedChatTarget, RECOMMENDED_CHAT_REPO, smallChatIntent, uploaderOf } from "./discovery-search";
import { isStarterChat } from "../lib/chat-model";
import { fmtGb } from "../lib/format";
import { normalizeCatalogSearchInput } from "../../shared-catalog/lib/catalog-search-input.mjs";
import { useDiscoverCatalog } from "../lib/discover-catalog";
import type { ChatTarget } from "../w1/ChatHandoff";
import { applyMachineSlot } from "../lib/strings";
import { W2 } from "../lib/locks-w2w5";
import { describeNetFailure } from "../lib/net-errors";
import { ModelPicks } from "../w1/ModelPicks";
import { useSavedModels, toggleSavedModel } from '../lib/saved-models';
import { useJobs } from './DownloadsSurface';
import { api as libraryApi, type LibraryView, type ModelRow } from '../lib/api';
import { RetryButton } from "../components/RetryButton";
import { BUNDLED_SHELF, bundledShelfFor, bundledTarget, QWEN3_1_7B } from "../home/bundled-models";
import { recommendedModelFor, type FirstModelPlatform } from "../one-minute/first-run-model";
import { isTauri, runProbe } from "../lib/tauri";
import { uxPolishOn } from "../ux-polish/flag";
import { friendlyModelName, distinctModelName } from "../lib/friendly-name";
import { memoryFit, modelFamily, plainFile, singleGguf } from "../lib/model-access";
import type { Fit } from "../lib/fit";
import { invoke } from "@tauri-apps/api/core";

import { BROWSE_KEY } from "./discover-navigation";
export { openFullList } from "./discover-navigation";

const discoverPage = (query: string, mode: "ready" | "all", cursor = 0) => api.catalogPage(smallChatIntent(query) ? "instruct" : query, mode, cursor);

/** Real native catalog reads. The list is navigation, never permission to run. */
export function RunAnythingDiscover({ onOpen, onDetails, os = "macos", home = false, top = null, starterJobs, platform: platformFixture }: {
  starterJobs?: React.ReactNode;
  /** Test/review fixture; the app reads OS, CPU and engine facts from the machine probe. */
  platform?: FirstModelPlatform;
  os?: string;
  /** Rendered first inside the page (home: Ask Tug + the Ready card). */
  top?: ReactNode;
  /** Home page (Ask Tug above): an h2 heading, and the bundled starter shelf whenever live rows are missing. */
  home?: boolean;
  onOpen: (target: ChatTarget, confirmed?: boolean) => void; onDetails: (id: string) => void;
}) {
  const features024 = useFeatures024();
  const saved = useSavedModels();
  const [jobs] = useJobs();
  const [library, setLibrary] = useState<LibraryView | null>(null);
  const libraryRead = useRef(0);
  const restoreInFlight = useRef(false);
  const [restoring, setRestoring] = useState(false);
  const [restoreNotice, setRestoreNotice] = useState("");
  const models = library?.models.filter(model => model.sizeBytes != null && model.sizeBytes > 0) ?? [];
  const putBack = async (id: string) => {
    if (restoreInFlight.current) return;
    restoreInFlight.current = true;
    setRestoring(true);
    setRestoreNotice("");
    try {
      const view = await libraryApi.libraryPutBack(id);
      ++libraryRead.current;
      setLibrary(view);
      const row = view.models.find(model => model.id === id);
      setRestoreNotice(row?.sizeBytes && row.sizeBytes > 0 ? `${row.name} is back in Library and its file is on disk.`
        : "The entry is back in Library. Its file is unavailable or couldn’t be measured. Download again or reconnect its drive.");
    } catch {
      setRestoreNotice("Couldn’t put the model back. Check Library and try again.");
      const version = ++libraryRead.current;
      void libraryApi.libraryGet().then(view => { if (libraryRead.current === version) setLibrary(view); }).catch(() => {});
    } finally {
      restoreInFlight.current = false;
      setRestoring(false);
    }
  };
  const [finder, setFinder] = useState(false);
  const [finderMemory, setFinderMemory] = useState<number | null>(null);
  const [task, setTask] = useState('All');
  const [saveError, setSaveError] = useState(false);
  useEffect(() => {
    const version = ++libraryRead.current;
    void libraryApi.libraryGet().then(view => { if (libraryRead.current === version) setLibrary(view); }).catch(() => {});
    return () => { ++libraryRead.current; };
  }, [jobs]);
  const save = (program: Program) => { try { toggleSavedModel(program); setSaveError(false); } catch { setSaveError(true); } };
  const [memoryBytes, setMemoryBytes] = useState(0);
  useEffect(() => { let alive = true; void api.machineMemory().then(m => { if (alive) setMemoryBytes(m.bytes); }).catch(() => {}); return () => { alive = false; }; }, []);
  // D-reco-gpu-updates: "Recommended" names the same file as the first "hi" and Home (recommendedModelFor).
  const [probedPlatform, setProbedPlatform] = useState<FirstModelPlatform | null>(null);
  useEffect(() => {
    if (platformFixture || !isTauri) return;
    let alive = true;
    void runProbe(() => {}).then(p => { if (alive) setProbedPlatform({ osFamily: p.osFamily, arch: p.arch, accelerator: p.accelerator, gemma4Supported: p.gemma4Supported }); }).catch(() => {});
    return () => { alive = false; };
  }, [platformFixture]);
  const platform = platformFixture ?? probedPlatform;
  const unifiedPick = platform && memoryBytes ? recommendedModelFor(memoryBytes, platform) : null;
  const isUnifiedPick = (p: Program) => !!unifiedPick && (p.fileName ?? "").split("/").pop() === unifiedPick.file
    && (p.repo.toLowerCase() === unifiedPick.repo.toLowerCase() || p.fileSizeBytes === unifiedPick.sizeBytes);
  const [draft, setDraft] = useState("");
  const [fitsOnly, setFitsOnly] = useState(() => {
    try { const fits = sessionStorage.getItem("hb:discover-fits") === "1"; sessionStorage.removeItem("hb:discover-fits"); return fits; } catch { return false; }
  });
  const [chatOnly, setChatOnly] = useState(false);
  // 0.2.117 (external review #14): searches list only models the app can run, unless the person asks for the rest.
  const [worksOnly, setWorksOnly] = useState(true);
  const [smallOnly, setSmallOnly] = useState(false);
  const [openingStarter, setOpeningStarter] = useState(false);
  const [exactError, setExactError] = useState<string | null>(null);
  // Keeps the retry button (as "Checking…") on screen while a retry runs.
  const [retrying, setRetrying] = useState(false);
  // Home shows Ask + the Ready card; the full list waits behind one link.
  const [browsing, setBrowsing] = useState(() => {
    // tug-ux-polish-op12: Discover opens on the list under the recommended card, never nearly empty.
    if (!home || uxPolishOn()) return true;
    try { const v = sessionStorage.getItem(BROWSE_KEY) === "1" || !!sessionStorage.getItem("hb:pending-discover-search"); sessionStorage.removeItem(BROWSE_KEY); return v; } catch { return false; }
  });
  const [focusRequested, setFocusRequested] = useState(() => { try { return sessionStorage.getItem("hb:discover-focus") === "1"; } catch { return false; } });
  useEffect(() => {
    if (!browsing || !focusRequested) return;
    const frame = requestAnimationFrame(() => {
      document.getElementById("ra-model-search")?.focus();
      setFocusRequested(false);
      try { sessionStorage.removeItem("hb:discover-focus"); } catch { /* optional */ }
    });
    return () => cancelAnimationFrame(frame);
  }, [browsing, focusRequested]);
  const listRef = useRef<HTMLDivElement>(null);
  const { state, run: loadCatalog, cancel } = useDiscoverCatalog(discoverPage);
  const generation = useRef(0);
  const run = useCallback((query: string, mode: "ready" | "all", cursor = 0) => {
    ++generation.current; setExactError(null);
    return loadCatalog(query, mode, cursor);
  }, [loadCatalog]);
  useEffect(() => {
    const pending = sessionStorage.getItem("hb:pending-discover-search");
    sessionStorage.removeItem("hb:pending-discover-search");
    if (pending) setDraft(pending);
    if (smallChatIntent(pending ?? "")) { setChatOnly(true); setSmallOnly(true); }
    void run(pending ?? "", "ready");
    return () => { ++generation.current; };
  }, [run]);
  useEffect(() => {
    const search = (event: Event) => {
      const query = String((event as CustomEvent<{ query?: string }>).detail?.query ?? "");
      sessionStorage.removeItem("hb:pending-discover-search");
      setBrowsing(true);
      try { sessionStorage.removeItem(BROWSE_KEY); } catch { /* optional */ }
      setDraft(query);
      if ((event as CustomEvent<{ focus?: boolean }>).detail?.focus) setFocusRequested(true);
      if (smallChatIntent(query)) { setChatOnly(true); setSmallOnly(true); }
      ++generation.current; setExactError(null);
      void run(query, "ready");
    };
    window.addEventListener("hb:discover-search", search);
    return () => window.removeEventListener("hb:discover-search", search);
  }, [run]);
  useEffect(() => {
    const showList = () => { setBrowsing(true); try { sessionStorage.removeItem(BROWSE_KEY); } catch { /* optional */ } };
    window.addEventListener("hb:discover-show-list", showList);
    return () => window.removeEventListener("hb:discover-show-list", showList);
  }, []);
  useEffect(() => {
    const showFits = () => { setFitsOnly(true); setBrowsing(true); try { sessionStorage.removeItem("hb:discover-fits"); sessionStorage.removeItem(BROWSE_KEY); } catch { /* optional */ } };
    window.addEventListener("hb:discover-show-fits", showFits);
    return () => window.removeEventListener("hb:discover-show-fits", showFits);
  }, []);
  const submit = async () => {
    if (features024.hfSearch) {
      const repo = hfRepo(draft);
      if (repo) {
        cancel(); const gen = ++generation.current; setExactError("Checking verified files for " + repo + "…");
        try { const id = await verifiedRepoTarget(repo); if (gen === generation.current) { setExactError(null); onDetails(id); } }
        catch (e) { if (gen === generation.current) setExactError(error024(e)); }
        return;
      }
      if (looksLikeLink(draft)) { cancel(); ++generation.current; setExactError("Paste a Hugging Face model URL or owner/repo. Dataset and Space links are not models."); return; }
    }
    const input = normalizeCatalogSearchInput(draft);
    if (!input.repo) {
      ++generation.current; setExactError(null);
      if (smallChatIntent(input.searchQuery)) { setChatOnly(true); setSmallOnly(true); }
      void run(input.searchQuery, state.mode as "ready" | "all"); return;
    }
    cancel(); const gen = ++generation.current;
    setExactError("Finding this exact model…");
    try {
      const id = await api.resolveRepo(input.repo);
      if (gen !== generation.current) return;
      setExactError(null);
      onDetails(id);
    } catch {
      if (gen === generation.current) setExactError("This model could not be resolved. Try again.");
    }
  };
  const openStarter = async () => {
    if (openingStarter) return;
    setOpeningStarter(true); setExactError(null);
    try { onOpen(await recommendedChatTarget()); }
    catch { setExactError("The starter model could not be checked. Try the starter button again when connected."); }
    finally { setOpeningStarter(false); }
  };
  // A stale, partial or saved list that still has rows is browsed quietly; only a failed read says so (fable-app-walk P2-14).
  const surface = state.error ? state.offline ? "offline" : state.pages.length ? "degraded" : "failure"
    : (state.degraded || state.stale || state.partial || state.savedAt) && !state.pages.length ? "degraded"
    : state.loading ? "loading" : state.pages.length ? "rows" : state.query ? "zero" : "empty";
  const failure = surface === "failure" ? describeNetFailure(state.error, state.offline) : null;
  const retry = async () => {
    setRetrying(true);
    try { await run(state.query, state.mode as "ready" | "all", state.cursor); } finally { setRetrying(false); }
  };
  const programs = (state.pages as unknown as Program[]).map(program => {
    const file = program.sampleFiles?.find(item => item.path === program.fileName && item.sha256 && item.sizeBytes > 0);
    const fileSizeBytes = file?.sizeBytes ?? program.fileSizeBytes;
    const fitRow = file?.fit ? file : program;
    return { ...program, fileSizeBytes, fit: exactFileFit(fitRow, fileSizeBytes, memoryBytes || fitOf(fitRow).machineBytes) };
  });
  const machine = os === "macos" ? "Mac" : os === "windows" ? "PC" : "computer";
  // Home never shows an empty list: bundled known-good files until live rows arrive.
  const bundled = home && !programs.length ? bundledShelfFor(memoryBytes) : [];
  const [bundledFit, setBundledFit] = useState<Record<string, Fit>>({});
  const showBundled = bundled.length > 0;
  const showPicks = !home && !programs.length && !state.loading;
  useEffect(() => {
    if ((!showBundled && !showPicks) || !isTauri) return;
    let alive = true;
    const picks = showBundled ? bundledShelfFor(memoryBytes) : [QWEN3_1_7B];
    void Promise.all(picks.map(async model => {
      const fit = await invoke<Fit>("fit_for_size", { sizeBytes: model.sizeBytes }).catch(() => null);
      return [model.id, fit] as const;
    })).then(results => { if (alive) setBundledFit(Object.fromEntries(results.filter((row): row is readonly [string, Fit] => !!row[1]))); });
    return () => { alive = false; };
  }, [showBundled, showPicks, memoryBytes]);
  const Heading = home && !uxPolishOn() ? "h2" : "h1";
  const filtered = filterDiscoveryPrograms(programs, { chat: chatOnly || task === "Chat", small: smallOnly, fits: fitsOnly, all: state.mode === "all" }).filter(p => {
    const purpose = discoveryPurpose(p) + ' ' + (p.task ?? '') + ' ' + p.name;
    const taskMatches = task === 'All' || (task === 'Chat' ? /chat|text-generation|writing/i : task === 'Vision' ? /vision|image/i : task === 'Embeddings' ? /embed|feature-extraction/i : /code|tool/i).test(purpose);
    return taskMatches && (!finder || !(finderMemory ?? memoryBytes / 1024 ** 3) || (p.fileSizeBytes != null && p.fileSizeBytes > 0 && p.fileSizeBytes <= (finderMemory ?? memoryBytes / 1024 ** 3) * 1024 ** 3 * .6));
  });
  // The default list (Ready to download, no search) opens on models that chat and fit, best first (fable-app-deep-eval 6).
  const defaultList = state.mode === "ready" && !state.query && !finder;
  const worksFilter = worksOnly && state.mode === "ready" && (task === "All" || task === "Chat");
  const works = worksFilter && !defaultList ? filtered.filter(chatCapable) : filtered;
  const worksHidden = filtered.length - works.length;
  const shown = defaultList && worksFilter ? defaultDiscoveryPrograms(filtered) : works;
  const hiddenHere = defaultList && worksFilter ? filtered.length - shown.length : 0;
  const groups = groupDiscoveryPrograms(shown, p => readinessOf(p) === "ready" && isStarterChat(p));
  if (home && !browsing) return <div className="page discover-shelf" data-testid="run-anything-discover">
    {top}
    <button type="button" className="inline-link home-browse" onClick={() => { setBrowsing(true); requestAnimationFrame(() => listRef.current?.scrollIntoView?.({ block: "start" })); }}>Or browse all models →</button>
  </div>;
  const startWith = friendlyModelName((unifiedPick ?? QWEN3_1_7B).label);
  return <div className="page discover-shelf" data-testid="run-anything-discover">
    {uxPolishOn() && home ? null : top}
    <div ref={listRef} />
    <div className="discover-heading"><div><Heading>{finder ? 'Find a model that fits' : 'Discover'}</Heading><p className="body">{finder ? 'Two quick questions. Results update as you answer.' : 'Find your next model. See what fits, then download it to this computer.'}</p></div>
      <button className="btn-quiet" onClick={() => { setFinder(v => !v); setFinderMemory(null); setTask('All'); }}>{finder ? 'See all models' : 'Find a model that fits'}</button></div>
    {/* tug-ux-polish-op12: Discover reads title, then the recommended pick, then the list. */}
    {uxPolishOn() && home ? top : null}
    {starterJobs}
    <form aria-label="Browse everything" onSubmit={e => { e.preventDefault(); void submit(); }}>
      <label className="sr-only" htmlFor="ra-model-search">Search models or paste a link to a model</label>
      <input className="searchbox" id="ra-model-search" maxLength={512} placeholder="Search models or paste a link to a model"
        value={draft} onChange={e => { ++generation.current; setDraft(e.target.value); setExactError(null); }} onKeyDown={e => { if (e.key === "Enter") { e.preventDefault(); void submit(); } }} />
      <button className="btn sm" type="submit">Search</button>
    </form>
    <div className={finder ? 'finder-layout' : ''}>
    {finder ? <aside className="finder-questions">
      <section className="finder-question"><span className="eyebrow">Question 1</span><h2>{memoryBytes ? `Your ${machine} has ${Math.round(memoryBytes / 1024 ** 3)} GB. Planning for another computer?` : 'How much memory does your computer have?'}</h2><p className="quiet">{memoryBytes ? 'Estimates don’t change your computer’s download checks.' : 'On a Mac: Apple menu → About This Mac.'}</p>
      <div className="finder-options">{[8, 16, 32, 64].map(gb => <button className="finder-option" key={gb} aria-pressed={(finderMemory ?? Math.round(memoryBytes / 1024 ** 3)) === gb} onClick={() => setFinderMemory(gb)}>{gb} GB{gb === 64 ? ' or more' : ''}</button>)}</div></section>
      <section className="finder-question"><span className="eyebrow">Question 2</span><h2>What do you want to do?</h2><div className="finder-options">{[['Chat', 'Chat & write'], ['Vision', 'Understand images'], ['Embeddings', 'Search my documents'], ['Tools', 'Code & tools']].map(([id, label]) => <button key={id} className="finder-option" aria-pressed={task === id} onClick={() => setTask(id)}>{label}</button>)}</div></section>
    </aside> : null}
    <section className="discovery-catalog" aria-label="Model results">
    {bundled.length ? <p className="quiet" role="status" aria-live="polite" data-testid="ra-starter-status">{surface === "offline" ? "You’re offline. The starter models below download when you’re back online." : state.loading || state.retryScheduled ? `Checking the latest models… you can start with ${startWith} below.` : "The model list is offline right now. The starter models below still work."}</p> : null}
    {bundled.length ? null : <div className="catalog-feedback">
      <p role="status" aria-live="polite" data-testid="ra-search-status">
        {surface === "loading" ? "Loading models…" : surface === "offline" ? "You are offline. Connect to search the model list."
          : failure ? (state.error === "catalog_unavailable" ? "The model list is offline right now. Try again." : failure.kind === "busy" ? "The model list is busy. Try again shortly." : failure.what)
          : surface === "degraded" ? programs.length ? "Some models are missing from the list right now. Browse the ones below or try again." : "The model list is incomplete right now. You can still start with the models below."
          : surface === "zero" ? "No models matched your search. Try a shorter name or browse all models." : surface === "empty" ? "No models in the list yet. Try the suggestions below or refresh." : ""}
      </p>
      {failure && !["busy", "unknown", "timeout"].includes(failure.kind) ? <p className="quiet" data-testid="ra-next-step">{failure.next}</p> : null}
      {retrying || ["offline", "failure", "degraded", "empty"].includes(surface) ? (state.retryBlocked && !state.loading ? <button className="btn sm" disabled>Retry</button> : <RetryButton label="Retry" className="btn sm" busy={state.loading} onRetry={retry} />) : null}
      {state.retryScheduled && ["offline", "failure", "degraded"].includes(surface) ? <p className="quiet">Trying again shortly.</p> : null}
    </div>}
    <div className="chips" role="group" aria-label="Show">
      <button className="chip" aria-pressed={state.mode === "ready"} onClick={() => { void run(state.query, "ready"); }}>Ready to download</button>
      <button className="chip" aria-pressed={state.mode === "all"} onClick={() => { void run(state.query, "all"); }}>All models</button>
      <button className="chip" aria-pressed={worksFilter} onClick={() => { if (worksFilter) setWorksOnly(false); else { setWorksOnly(true); if (state.mode !== "ready") void run(state.query, "ready"); } }}>Works in the app</button>
      <button className="chip" aria-pressed={chatOnly} onClick={() => setChatOnly(v => !v)}>Chat models</button>
      <button className="chip" aria-pressed={smallOnly} onClick={() => setSmallOnly(v => !v)}>Small downloads · under 2 GB</button>
      <button className="chip" aria-pressed={fitsOnly} onClick={() => setFitsOnly(v => !v)}>Should fit this {machine}</button>
    </div>
    <p className="quiet">The list can change. Each model’s file and license are checked before download.</p>
    {exactError ? <p role="status">{exactError}</p> : null}
    {restoreNotice ? <p role="status">{restoreNotice}</p> : null}
    {bundled.length ? <section className="discover-results" aria-label="Starter models" data-testid="bundled-shelf">
      {bundled.map(b => {
        const local = models.some(model => exactLibraryFile(model, b.id, b.file, jobs, b.sha256));
        const deletedId = !local ? deletedModelFor(b.id, b.file, jobs, library, b.sha256) : null;
        return <article className="pcard redesign-model-card" key={b.id} data-model-id={b.id} data-bundled="true">
          <div className="model-card-top"><ModelIdentity model={{ repo: b.repo, name: b.label, task: "text-generation" }}/><div><h2><button className="model-title" onClick={() => onOpen(bundledTarget(b))}>{distinctModelName(b.label)}</button></h2><p className="quiet" title={b.repo}>{b.repo}</p></div></div>
          <p className="model-description">{b.note}</p>
          <p className="model-meta">{fmtGb(b.sizeBytes)} · {b.task === 'code' ? 'Code' : 'Chat'}</p>
          <FitMeter row={{fit: bundledFit[b.id]}} machine={machine} />
          <div className="model-card-foot"><span className={`badge ${local ? 'ok' : ''}`}>{local ? 'Downloaded' : deletedId ? 'In Recently deleted' : 'Not downloaded'}</span>{deletedId && <button className="btn sm" disabled={restoring} onClick={() => void putBack(deletedId)}>Put back</button>}<button className="btn sm" disabled={restoring} onClick={() => onOpen(bundledTarget(b))}>Download</button></div>
        </article>;
      })}
    </section> : null}
    {showPicks ? <section className="discover-picks" aria-labelledby="model-picks-title" data-testid="recommended-starter">
      <h2 id="model-picks-title">{memoryBytes ? `Good places to start · ${Math.round(memoryBytes / 1024 ** 3)} GB memory` : 'Good places to start'}</h2>
      <p className="quiet">Memory estimates, not a promise of speed or quality. Each choice checks the current file and chat support before download.</p>
      <div className="model-picks-grid"><ModelPicks memoryBytes={memoryBytes} starterFit={bundledFit[QWEN3_1_7B.id]} machine={machine} disabled={openingStarter} onChoose={pick => {
        if (pick.repo === RECOMMENDED_CHAT_REPO) void openStarter();
        else onDetails(pick.id);
      }} /></div>
      {memoryBytes > 0 && memoryBytes < 7.5 * 1024 ** 3 ? <p>No starter recommendation for this memory size. Browse the list and check each model’s fit.</p> : null}
    </section> : null}
    <p className="quiet" role="status" aria-live="polite" data-testid="ra-result-count">{bundled.length ? `${bundled.length} starter models` : state.loading && !programs.length ? "Checking the model list…" : ["degraded", "offline", "failure"].includes(surface) || !state.total || state.total <= groups.length ? groups.length ? `${groups.length} ${groups.length === 1 ? "model" : "models"}` : "" : `${groups.length} shown · ${state.total} models in the list`}</p>
    {state.savedAt ? <p className="quiet">Showing saved list from {new Date(state.savedAt).toLocaleString()}.</p> : null}
    <div className="discover-results">
    {saveError ? <p role="alert">Couldn’t save this model on this device. Try again.</p> : null}
    {groups.map(({ lead: p, others }) => {
      const fileName = p.fileName;
      const evidence = p.sampleFiles?.find(file => file.path === fileName && file.sha256 && file.sizeBytes > 0);
      const size = p.fileSizeBytes;
      const fit = fitOf(p);
      const bundledPin = [unifiedPick, ...BUNDLED_SHELF].find(model => model && model.id === p.id
        && model.repo.toLowerCase() === p.repo.toLowerCase() && model.file === fileName && model.sizeBytes === size);
      const exactHash = evidence && evidence.sizeBytes === size && /^[0-9a-f]{64}$/i.test(evidence.sha256 ?? "")
        ? evidence.sha256 : bundledPin?.sha256;
      const local = models.some(model => exactLibraryFile(model, p.id, fileName, jobs, evidence?.sha256) ||
        (!evidence?.sha256 && !!fileName && (model.name === p.repo || model.name === `${p.owner}/${p.name}`)
          && basename(model.path) === basename(fileName)));
      const deletedId = !local ? deletedModelFor(p.id, fileName, jobs, library, evidence?.sha256) : null;
      const job = jobs.filter(j => j.programId === p.id && j.state !== 'cancelled' && (!fileName || j.fileName === fileName) && !(library && deletedDownload(j, models))).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))[0];
      const isSaved = saved.some(row => row.id === p.id);
      const status = local ? 'Downloaded' : job ? job.state === 'checking' || job.state === 'hashResume' ? 'Verifying' : job.state === 'paused' ? 'Paused' : job.state === 'offline' ? 'Offline' : job.state === 'ready' ? 'Download complete' : ['failed', 'mismatch', 'checkFailed', 'diskFull', 'partialVanished', 'checkUnavailable', 'unwatched', 'interrupted', 'stalled'].includes(job.state) ? 'Needs attention' : 'Downloading' : deletedId ? 'In Recently deleted' : isSaved ? 'Saved' : 'Not downloaded';
      return <article className="pcard redesign-model-card" key={p.id} data-model-id={p.id}>
        <div className="model-card-top"><ModelIdentity model={p}/><div><h2><button className="model-title" onClick={() => { catalogStore.rememberProgram(p); onDetails(p.id); }}>{distinctModelName(p.name || p.repo)}</button></h2><p className="quiet" title={p.repo}>{p.repo}</p>{isUnifiedPick(p) ? <span className="badge ok">Recommended</span> : others.length && readinessOf(p) === "ready" && isStarterChat(p) ? <span className="badge">Best upload</span> : null}</div></div>
        <p className="model-description">{discoveryPurpose(p).replace('in Open', 'before download')}</p>
        <p className="model-meta" data-testid="plain-file-line">{plainFile(fileName, size && size > 0 ? fmtGb(size) : 'Size unknown')} · {plainTask(p.task)}</p>
        <FitMeter row={p} machine={machine} />
        {fit.class === 'fits' ? <span className="badge ok">Should fit this {machine}</span> : null}
        {fit.class === 'tooBig' ? <TooBigNote program={p} programs={programs} os={os} onOpen={q => { catalogStore.rememberProgram(q); onDetails(q.id); }} /> : null}
        <div className="model-card-foot">
          <span className={`badge ${local ? 'ok' : job ? 'accent' : ''}`}>{status}</span>
          {deletedId && !job && <button className="btn sm" disabled={restoring} onClick={() => void putBack(deletedId)}>Put back</button>}
          {oneClick(p, local, !!job) && fileName && size ? <button className="btn sm"
            data-testid={exactHash ? "one-click-chat" : undefined} onClick={() => {
              catalogStore.rememberProgram(p);
              onOpen({
                model: p.id, repo: p.repo, file: fileName, sizeBytes: size, runtime: "gguf",
                ...(exactHash ? { sha256: exactHash } : {}),
                shownAs: { uploader: p.owner || uploaderOf(p), name: p.name || p.repo.split("/").pop() || p.repo, repo: p.repo, file: fileName, sizeBytes: size },
              }, !!exactHash);
            }}>{exactHash ? "Download and chat" : "Check and chat"}</button>
            : <button className="btn sm" onClick={() => { catalogStore.rememberProgram(p); onDetails(p.id); }}>{local ? 'Open' : job ? 'View download' : fit.class === 'tooBig' ? 'Details' : isStarterChat(p) ? 'Download' : 'Check this model'}</button>}
        </div>
        {others.length ? <p className="quiet" data-testid="other-uploads">Also uploaded by {others.map((q, i) => <span key={q.id}>{i ? ', ' : ''}<button type="button" className="inline-link" style={{ display: 'inline', padding: 0, minHeight: 0 }} onClick={() => { catalogStore.rememberProgram(q); onDetails(q.id); }}>{uploaderOf(q)}</button></span>)}</p> : null}
        <button className="inline-link save-model" aria-pressed={isSaved} onClick={() => save(p)}>{isSaved ? 'Saved for later ✓' : 'Save for later'}</button>
      </article>;
    })}
    </div>
    {worksHidden > 0 ? <p className="quiet" data-testid="ra-works-hidden">{worksHidden === 1 ? "1 more model isn’t a chat model this app can use yet." : `${worksHidden} more models aren’t chat models this app can use yet.`} <button type="button" className="inline-link" onClick={() => setWorksOnly(false)}>Show them too</button></p> : null}
    {hiddenHere > 0 ? <p className="quiet" data-testid="ra-hidden-note">{hiddenHere} more {hiddenHere === 1 ? "model" : "models"} cannot run on this {machine} (image input, too big, or another task). <button type="button" className="inline-link" onClick={() => { void run(state.query, "all"); }}>Show all models</button></p> : null}
    {!shown.length && programs.length > 0 && finder ? <p role="status">No models on this page match these answers. Try another task, load more models, or choose See all models.</p> : null}
    {!shown.length && programs.length > 0 && (fitsOnly || chatOnly || smallOnly) ? <p>No files on this page match these filters. Try the suggestions above, another page, or <button className="inline-link" onClick={() => { setFitsOnly(false); setChatOnly(false); setSmallOnly(false); }}>Clear filters</button>.</p> : null}
    {state.nextCursor ? <button className="btn" disabled={state.loading} onClick={() => { void run(state.query, state.mode as "ready" | "all", Number(state.nextCursor)); }}>Load more</button> : null}
    </section></div>
  </div>;
}

export { modelFamily };

const basename = (path: string) => path.split(/[\\/]/).pop();
function exactLibraryFile(model: ModelRow, programId: string, file: string | null, jobs: Job[], sha256?: string | null) {
  return jobs.some(job => job.programId === programId && job.state === "ready" && job.libraryModelId === model.id
    && (!file || job.fileName === file) && (!sha256 || job.expectedSha256 === sha256))
    || (!!sha256 && !!file && model.sha256 === sha256 && basename(model.path) === basename(file));
}
export function deletedModelFor(programId: string, file: string | null, jobs: Job[], library: LibraryView | null, sha256?: string | null) {
  const matches = library?.deleted.filter(entry => entry.kind === "model" && exactLibraryFile(entry.item, programId, file, jobs, sha256));
  return matches?.length === 1 ? matches[0].item.id : null;
}

/** D-redownload: a finished download bound to a Library row that no longer exists (the model was deleted). */
export function deletedDownload(job: Job, models: ModelRow[]): boolean {
  return job.state === "ready" && !!job.libraryModelId && !models.some((m) => m.id === job.libraryModelId);
}

/** The largest download-ready sibling of the same family that fits this computer. */
export function smallerSibling(program: Program, programs: Program[]): Program | null {
  const family = modelFamily(program.repo);
  return programs
    .filter((q) => q.id !== program.id && modelFamily(q.repo) === family && fitOf(q).class === "fits" && readinessOf(q) === "ready")
    .sort((a, b) => (b.fileSizeBytes ?? 0) - (a.fileSizeBytes ?? 0))[0] ?? null;
}

/** The chip is a label, not a button. "Why?" explains and offers a smaller model of the same family. */
export function TooBigNote({ program, programs, os, onOpen }: { program: Program; programs: Program[]; os: string; onOpen: (p: Program) => void }) {
  const [open, setOpen] = useState(false);
  const fit = fitOf(program);
  const gb = (bytes: number | null | undefined) => Math.max(1, Math.round((bytes ?? 0) / 1024 ** 3));
  const sibling = open ? smallerSibling(program, programs) : null;
  return <div className="too-big-note">
    <p className="model-chip too-big">{applyMachineSlot(W2.TOO_BIG_CHIP, os)}</p>
    <button type="button" className="btn-quiet" aria-expanded={open} onClick={() => setOpen((v) => !v)}>{open ? "Hide" : "Why?"}</button>
    {open ? <div className="quiet" data-testid="too-big-why">
      <p>{fit.needsBytes && fit.machineBytes
        ? applyMachineSlot(`It needs about ${gb(fit.needsBytes)} GB of memory to run, and this Mac has ${gb(fit.machineBytes)} GB.`, os)
        : applyMachineSlot("It needs more memory than this Mac has.", os)}</p>
      {sibling ? <p>A smaller model from the same family is ready: <button type="button" className="inline-link" onClick={() => onOpen(sibling)}>{modelIdentity(sibling)}</button></p>
        : <p>No smaller model from this family is ready in these results. Try “Small downloads · under 2 GB”.</p>}
    </div> : null}
  </div>;
}

/**
 * Move 20: one click from the list to the chat handoff, only for a verified
 * single GGUF that is download ready and should fit. A card can authorize the
 * download only when it shows that exact file and has its matching digest.
 */
/** novice-journey-20261110: a card names the job in plain words, never a raw pipeline tag like "text-generation". */
export function plainTask(task: string | null | undefined): string {
  const t = (task ?? '').toLowerCase();
  if (!t) return 'Model';
  if (/code/.test(t)) return 'Code';
  if (/image-text-to-text|vision|visual/.test(t)) return 'Chat about images';
  if (/text-generation|conversational|chat/.test(t)) return 'Chat and writing';
  if (/embed|feature-extraction|sentence-similarity/.test(t)) return 'Search helper';
  if (/speech|audio|asr/.test(t)) return 'Speech';
  if (/text-to-image|diffusion/.test(t)) return 'Makes images';
  return task!;
}
export function oneClick(p: Program, local: boolean, hasJob: boolean): boolean {
  // Only a checked chat file gets "Download and chat"; "Chat support has not been checked" gets "Check this model" (fable-app-walk P1-3).
  return !local && !hasJob && fitOf(p).class === "fits" && readinessOf(p) === "ready"
    && !p.stale && !p.degraded && !p.partial && singleGguf(p.fileName) && !!p.fileSizeBytes && /text-generation|conversational/i.test(p.task ?? "") && isStarterChat(p);
}

/** A small bar: how much of this computer's memory the model needs. Words carry the meaning; the bar is decoration. */
export function FitMeter({ row, machine }: { row: { fit?: Fit | null }; machine: string }) {
  const m = memoryFit(row, machine);
  if (m.share == null) return <p className="fit-meter-line">Fit unknown{fitOf(row).needsBytes ? ` · ${m.line}` : ""}</p>;
  return <div className={`fit-meter fit-${m.tone}`} data-testid="fit-meter">
    <div className="fit-meter-bar" aria-hidden="true"><span style={{ width: `${Math.max(4, Math.round(m.share * 100))}%` }} /></div>
    <span className="fit-meter-line">{m.line}</span>
  </div>;
}
