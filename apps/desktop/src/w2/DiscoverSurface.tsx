/**
 * Discover surface: `/app/discover` (shelf) and `/app/discover/{id}` (detail).
 * Holds the catalog, the measured machine memory, the live job list so the
 * detail screen knows whether this program is already downloaded + checked,
 * and the live engine status — the G1-D1-RR binding ("Running on this Mac.")
 * is TRUE only for a program whose checked file is the model the engine is
 * running right now.
 */
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Job, type Program, type ServeCheck } from "../lib/bridge";
import { catalogStore, useCatalogStore } from "../lib/catalog-store";
import { api as engineApi, type EngineStatus, type ModelRow } from "../lib/api";
import { RunAnythingDiscover, deletedDownload } from "./RunAnythingDiscover";
import { takeRecommendedChatRequest } from "../lib/chat-recovery";
import { recommendedChatTarget } from "./discovery-search";

import { ChatHandoff, type ChatTarget } from "../w1/ChatHandoff";
import { RUN_ANYTHING_CATALOG } from "../lib/convergence";
import { Discover } from "./Discover";
import { Detail } from "./Detail";
import { useJobs } from "./DownloadsSurface";
import { PrepStatus } from "../w1/PrepStatus";
import { prepForChoice, takeHandedChoice, type PrepOutcome } from "../w1/prep";
import { readEstimate } from "../w1/Questionnaire";
import { RetryButton } from "../components/RetryButton";
import { HardwareRecommendationCard } from "../components/HardwareRecommendationCard";
import { useFeatures024 } from "../lib/desktop024";
// Home's top and the download chat load on demand (keeps the startup chunk small).

// Keep existing consumers compatible while the shell imports the light hook.
import { useEngineStatus } from "../lib/use-engine-status";
export { useEngineStatus } from "../lib/use-engine-status";

/** Programs with a proven local run RIGHT NOW: ready job (SHA matched) → library row → the engine's loaded model. */
export function runningProgramIds(jobs: Job[], status: EngineStatus | null): Set<string> {
  const out = new Set<string>();
  if (!status || !status.modelId || (status.state !== "ready" && status.state !== "generating")) return out;
  for (const j of jobs) {
    if (j.state === "ready" && j.check?.verdict === "matched" && j.libraryModelId && j.libraryModelId === status.modelId) out.add(j.programId);
  }
  return out;
}

/**
 * BHD-DESK-SB-2 binding: programs that are on this Mac or coming down to it — a
 * download record in any state except the ones that leave nothing usable.
 */
export function onThisMacProgramIds(jobs: Job[]): Set<string> {
  const gone = new Set(["cancelled", "failed", "partialVanished", "mismatch"]);
  return new Set(jobs.filter((j) => !gone.has(j.state)).map((j) => j.programId));
}

/** Download records identify catalog models exactly. Imports can match their owner/name or file. */
export function libraryModelFor(program: Program, jobs: Job[], models: ModelRow[]): string | null {
  const recorded = jobs.find((j) => j.programId === program.id && j.libraryModelId && models.some((m) => m.id === j.libraryModelId));
  if (recorded?.libraryModelId) return recorded.libraryModelId;
  const identity = `${program.owner}/${program.name}`;
  return models.find((m) => m.name === program.repo || m.name === identity
    || (!!program.fileName && m.name === program.name && m.path.split("/").pop() === program.fileName.split("/").pop()))?.id ?? null;
}

/**
 * D-redownload: the newest download record for this program, unless it is a
 * finished download whose Library row is gone (the model was deleted). Until
 * the Library answers (`models` null) the record is kept as is.
 */
export function currentJobFor(program: Pick<Program, "id">, jobs: Job[], models: ModelRow[] | null): Job | null {
  const job = jobs.filter((j) => j.programId === program.id).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))[0] ?? null;
  return job && models && deletedDownload(job, models) ? null : job;
}

export function DiscoverSurface({ programId, os, onNavigate, onRequestModel }: {
  programId: string | null;
  os: string;
  onNavigate: (route: string) => void;
  onRequestModel: (id: string | null) => void;
}) {
  const [chatTarget, setChatTarget] = useState<ChatTarget | null>(null);
  /** "Download and chat" on the home card is the person's confirmation; every exact-file check still runs. */
  const [chatPreconfirmed, setChatPreconfirmed] = useState(false);
  const home = false;
  const [recoveryError, setRecoveryError] = useState<string | null>(null);
  const openRecovery = async () => {
    setRecoveryError(null);
    try { setChatTarget(await recommendedChatTarget()); }
    catch { setRecoveryError("The recommended model could not be checked. Connect and try again. Your question is kept."); }
  };
  useEffect(() => {
    if (takeRecommendedChatRequest()) void openRecovery();
  }, []);
  const [detailAttempt, setDetailAttempt] = useState(0);
  const [detailRetrying, setDetailRetrying] = useState(false);
  const [detailLookup, setDetailLookup] = useState<{id: string; check: ServeCheck | null; error: string | null} | null>(null);
  const { view, machine, rows, announcement } = useCatalogStore();
  const [jobs] = useJobs();
  const [models, setModels] = useState<ModelRow[]>([]);
  const [modelsLoaded, setModelsLoaded] = useState(false);
  const status = useEngineStatus();
  const running = useMemo(() => runningProgramIds(jobs, status), [jobs, status]);
  const onThisMac = useMemo(() => onThisMacProgramIds(jobs), [jobs]);
  const choice = useRef(takeHandedChoice());
  const [prep, setPrep] = useState<PrepOutcome | null>(null);
  const features024 = useFeatures024();
  const savedScroll = useRef((() => { try { return Number(sessionStorage.getItem("hb:discover-scroll")) || 0; } catch { return 0; } })());
  const restoringScroll = useRef(false);
  useLayoutEffect(() => {
    if (programId || chatTarget) return;
    const main = document.getElementById("main-content");
    const remember = () => { if (main && !restoringScroll.current) { savedScroll.current = main.scrollTop; try { sessionStorage.setItem("hb:discover-scroll", String(main.scrollTop)); } catch { /* optional */ } } };
    main?.addEventListener("scroll", remember);
    return () => { main?.removeEventListener("scroll", remember); };
  }, [programId, chatTarget]);
  const needsLegacyCatalog = !!programId || !RUN_ANYTHING_CATALOG;
  useEffect(() => { if (needsLegacyCatalog) void catalogStore.ensureLoaded(); }, [needsLegacyCatalog]);
  useEffect(() => {
    if (!programId) { setDetailLookup(null); return; }
    let current = true;
    setDetailLookup({id: programId, check: null, error: null});
    void catalogStore.resolveProgram(programId).then(check => {
      if (current) setDetailLookup({id: programId, check, error: null});
    }).catch(() => {
      if (current) setDetailLookup({id: programId, check: null, error: "Couldn’t check this model. Try again."});
    }).finally(() => { if (current) setDetailRetrying(false); });
    return () => { current = false; };
  }, [programId, detailAttempt]);
  useEffect(() => {
    if (!needsLegacyCatalog) return;
    let alive = true;
    engineApi.libraryGet().then((v) => { if (alive) { setModels(v.models); setModelsLoaded(true); } }).catch(() => {});
    return () => { alive = false; };
  }, [jobs, needsLegacyCatalog]);
  // The shell resets scroll in its layout effect. Rows can arrive later, so
  // retry while the shelf grows, but stop as soon as the person interacts.
  useEffect(() => {
    const main = document.getElementById("main-content");
    if (!main) return;
    if (programId || chatTarget) { restoringScroll.current = false; main.scrollTop = 0; return; }
    const target = savedScroll.current;
    if (!target) return;
    let stopped = false;
    const observer = new MutationObserver(() => restore());
    const stop = () => { stopped = true; restoringScroll.current = false; observer.disconnect(); };
    const restore = () => {
      if (stopped) return;
      restoringScroll.current = true;
      main.scrollTop = target;
      if (Math.abs(main.scrollTop - target) < 1) stop();
    };
    observer.observe(main, { childList: true, subtree: true });
    main.addEventListener("wheel", stop, { passive: true });
    main.addEventListener("touchstart", stop, { passive: true });
    main.addEventListener("keydown", stop);
    restore();
    return () => { stop(); main.removeEventListener("wheel", stop); main.removeEventListener("touchstart", stop); main.removeEventListener("keydown", stop); };
  }, [programId, chatTarget]);

  const programs = view?.catalog?.programs ?? [];
  const program = programId ? rows[programId] ?? null : null;
  const existing = program ? currentJobFor(program, jobs, modelsLoaded ? models : null) : null;
  const libraryModelId = program ? libraryModelFor(program, jobs, models) : null;
  const open = (id: string) => {
    if (!programId && !chatTarget) {
      savedScroll.current = document.getElementById("main-content")?.scrollTop ?? 0;
      try { sessionStorage.setItem("hb:discover-scroll", String(savedScroll.current)); } catch { /* optional */ }
    }
    onNavigate(`/app/discover/${encodeURIComponent(id)}`);
  };

  return <>
    {recoveryError ? <div className="page" role="status"><p>{recoveryError}</p><button className="btn" onClick={() => { void openRecovery(); }}>Try recommended model again</button></div> : null}
    {chatTarget ? <ChatHandoff key={`${chatTarget.model}/${chatTarget.file ?? ""}`} target={chatTarget} preconfirmed={chatPreconfirmed}
      onReady={id => { onRequestModel(id); onNavigate("/app/chat"); }}
      onBrowse={() => { setChatTarget(null); setChatPreconfirmed(false); }}
      onDetails={() => { setChatTarget(null); setChatPreconfirmed(false); open(chatTarget.model); }} /> : null}
    <div hidden={!!chatTarget}>
    <p className="sr-only" role="status" aria-live="polite" aria-atomic="true" data-testid="catalog-announcement">{announcement}</p>
    <div hidden={!!programId} data-testid="discover-shelf">
      <HardwareRecommendationCard enabled={features024.hardwareReco && !home} />
      {RUN_ANYTHING_CATALOG ? <RunAnythingDiscover os={os} home={false} onOpen={(target, confirmed = false) => { savedScroll.current = document.getElementById("main-content")?.scrollTop ?? 0; setChatPreconfirmed(confirmed); setChatTarget(target); }} onDetails={open} /> : <Discover
        os={os}
        onOpen={open}
        onCheckMachine={() => onNavigate("/firstrun/check")}
        onStartChatting={() => onNavigate("/app/chat")}
        onOpenLocal={id => {
          const local = programs.find(p => p.id === id);
          const modelId = local && libraryModelFor(local, jobs, models);
          if (modelId) { onRequestModel(modelId); onNavigate("/app/chat"); }
        }}
        downloadStates={Object.fromEntries(programs.map(p => {
          const modelId = libraryModelFor(p, jobs, models);
          if (modelId) return [p.id, models.find(m => m.id === modelId)?.appManaged ? "Downloaded" : "Added from a file"];
          const job = currentJobFor(p, jobs, modelsLoaded ? models : null);
          return [p.id, !job || job.state === "cancelled" ? "Not downloaded" : job.state === "paused" ? "Download paused" : ["queued", "connecting", "getting", "checking", "hashResume"].includes(job.state) ? "Downloading" : "Download needs attention"];
        }))}
        onQuestions={() => onNavigate("/firstrun/questions")}
        runningProgramIds={running}
        onThisMacIds={onThisMac}
        estimateWeak={readEstimate() === "weak"}
        onCatalog={(programs) => {
          const c = choice.current;
          if (!c) return;
          choice.current = null;
          void prepForChoice(c, programs).then(setPrep);
        }}
        topSlot={prep ? <PrepStatus outcome={prep} /> : null}
      />}
    </div>
    {programId ? program && detailLookup?.id === programId && detailLookup.check ? <Detail
      key={program.id}
      program={program}
      initialCheck={detailLookup.check}
      onPlan={(check) => catalogStore.applyPlan(program.id, check)}
      programs={programs}
      machineBytes={machine?.bytes ?? 0}
      os={os}
      existingJob={existing}
      libraryModelId={libraryModelId}
      runningHere={running.has(program.id)}
      onBack={() => { try { sessionStorage.setItem("hb:discover-browse", "1"); } catch { /* optional */ } window.dispatchEvent(new Event("hb:discover-show-list")); onNavigate("/app/discover"); }}
      onSeeFits={() => { try { sessionStorage.setItem("hb:discover-fits", "1"); sessionStorage.setItem("hb:discover-browse", "1"); } catch { /* storage is optional */ } window.dispatchEvent(new Event("hb:discover-show-fits")); onNavigate("/app/discover"); }}
      onOpenProgram={open}
      onOpenTarget={target => { setChatPreconfirmed(false); setChatTarget(target); }}
      onCheckMachine={() => onNavigate("/firstrun/check")}
      onStartChatting={(preparedId) => {
        const modelId = preparedId ?? libraryModelId;
        if (modelId) onRequestModel(modelId);
        onNavigate("/app/chat");
      }}
      onDownloadStarted={(j) => { try { sessionStorage.setItem("hb:library-job", j.id); } catch { /* optional */ } onNavigate("/app/library"); }}
      onOpenRail={(id) => { try { sessionStorage.setItem("hb:library-job", id); } catch { /* optional */ } onNavigate("/app/library"); }}
    /> : <div className="page" data-testid="model-detail-loading">
      <p className="body" role="status">{detailLookup?.id === programId && detailLookup.error ? detailLookup.error : "Getting the model…"}</p>
      {detailRetrying || (detailLookup?.id === programId && detailLookup.error) ? <RetryButton busy={detailRetrying} onRetry={() => { setDetailRetrying(true); setDetailAttempt(n => n + 1); }} /> : null}
      <button className="btn-quiet" onClick={() => onNavigate("/app/discover")}>‹ Discover</button>
    </div> : null}
    </div>
  </>;
}
