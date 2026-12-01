import { distinctModelName } from "../lib/friendly-name";
import { ModelIdentity } from "../components/ModelIdentity";
/**
 * F2 · Discover shelf (W2 proposal §6.1–6.7). Frames: w2_f2_shelf (+_empty,
 * _loading, _offline, _partial, _stale), w2_f2_search, w2_f2_noresults (+cb1),
 * w2_f2_expert, w2_f2_showanyway, w2_f2_machineunknown.
 *
 * Honesty: the program list is the REAL catalog (or its dated cache — never
 * silently stale). Fit rows come from the shared fit rule and the MEASURED
 * machine memory. The "Your match" card renders only when a hosted, fitting
 * chat program exists (T2 binding: the obtainability line never renders for a
 * file that isn't hosted). No Download button on this shelf arms a download —
 * the detail screen's serve check gates every byte.
 *
 * GAP 1 · G1-D1 (run-first, BUILD_GAPS_LOCKS): a program the catalog reports
 * withheld (`downloadReadyHint:false`) renders the withheld row — no download
 * button, no size, no fit dot (C18-N7) — and the quiet notify door, which opens
 * the D2-B3 parked card while the notify backend is parked (stores nothing).
 * `Running on this Mac.` + [Start chatting] render ONLY for a program with a
 * proven local run on this machine: its checked file is the model the engine
 * is running right now (`runningProgramIds`, computed by the surface from the
 * ONE download record + the live engine status). The row flips back to the
 * download card automatically when the catalog reports downloadReady:true.
 */
import { hfRepo, looksLikeLink, verifiedRepoTarget } from "./hf-search";
import { useFeatures024, error024 } from "../lib/desktop024";
import { useEffect, useMemo, useState, useRef, type ReactNode } from "react";
import { W2, W5 } from "../lib/locks-w2w5";
import { type CatalogView, type MachineMemory, type Program, modelIdentity, readinessOf } from "../lib/bridge";
import { catalogStore, useCatalogStore } from "../lib/catalog-store";
import { ModelChips } from "./ModelChips";
import { filterFits, fitOf, type Fit } from "../lib/fit";
import { aboutGb, fmtGb, listTime } from "../lib/format";
import { applyMachineSlot } from "../lib/strings";
import { LONG_WAIT_DAYS } from "../lib/convergence";
import { NotifyDoor } from "./NotifyCard";
import { Sheet } from "../lib/Sheet";
import { licenseCounts, licenseFromMetadata } from "../lib/labels";
import { LicenseLine, ScanFlagLines } from "../lib/LabelLines";
import { useSavedModels, toggleSavedModel } from "../lib/saved-models";
import { nonChatModel } from "../lib/chat-model";

/** Re-exported for the surfaces that open the notify card (BHD-DESK-N1/N2). */
export { ParkedNotifyCard, NotifyDoor } from "./NotifyCard";

const DAY = 86_400;

/**
 * BHD-DESK-LW-1 — the long-wait predicate: a withheld row whose first-seen
 * date (local first-seen store) is more than LONG_WAIT_DAYS old. No stored date
 * → unknown → never the long-wait variant.
 */
export function isLongWait(p: Program, nowEpoch = Math.floor(Date.now() / 1000)): boolean {
  if (p.downloadReadyHint || !p.firstSeenEpoch) return false;
  return nowEpoch - p.firstSeenEpoch > LONG_WAIT_DAYS * DAY;
}

/** `{date}` for LW-1: "August 20" (the frame), with the year when it isn't this year. */
export function firstSeenDate(epoch: number, now = new Date()): string {
  const d = new Date(epoch * 1000);
  const md = d.toLocaleDateString(undefined, { month: "long", day: "numeric" });
  return d.getFullYear() === now.getFullYear() ? md : `${md}, ${d.getFullYear()}`;
}

const GB2 = 2_000_000_000; // MB-UNIT-SITEWIDE: decimal, like every size the rows show

export type Chip = "chat" | "code" | "pictures" | "fits" | "small";
type ExpertSize = "any" | "small" | "medium" | "large";

export function fitRow(fit: Fit, os: string, unknownAction?: () => void) {
  const slot = (t: string) => applyMachineSlot(t, os);
  const have = Math.round(fit.machineBytes / 1024 ** 3);
  if ((fit.class === "unknown" || !fit.needsBytes) && fit.machineBytes > 0) {
    return <p className="fitrow">{W2.SIZE_UNKNOWN}</p>;
  }
  if (fit.class === "unknown" || !fit.needsBytes) {
    return (
      <p className="fitrow">
        {W2.FIT_UNKNOWN}{" "}
        {unknownAction ? (
          <button className="inline-link" onClick={unknownAction}>
            [{W2.FIT_UNKNOWN_ACTION}]
          </button>
        ) : null}
      </p>
    );
  }
  const verdict =
    fit.class === "tooBig"
      ? W2.TOO_BIG_VERDICT
      : fit.class === "streams"
        ? "Runs with expert streaming from your SSD"
        : fit.class === "cluster"
          ? "Runs across your computers; slow"
          : W2.FITS_VERDICT;
  return <p className="fitrow" data-testid="model-fit">{slot(W2.FIT_SENTENCE(aboutGb(fit.needsBytes), have, verdict))}</p>;

}

export function isChat(p: Program) {
  return !nonChatModel(p) && ["text-generation", "conversational", "text2text-generation"].includes(p.task.toLowerCase());
}
export function isCode(p: Program) {
  return p.tags.some((t) => t.includes("code")) || /code/i.test(p.name);
}
export function isPictures(p: Program) {
  return p.task.toLowerCase() === "text-to-image";
}

/**
 * The Discover sub-line composition. STATE-A: G1-D1-SUB. STATE-B (W4-STATEB-SUB):
 * (a) one ready → D4-1 + W1-B-REST · (b) several ready → D4-2 + W1-B-REST ·
 * (d) all ready → BHD-DESK-SB-1 + SB-2 (rest line + notify doors omitted). (c) pack-partial
 * needs pack data the catalog does not carry yet — dormant. Empty → the W2 hero.
 */
export function discoverSub(readyNames: string[], anyWithheld: boolean, anyOnThisMac = false, runnableNames?: string[]): string[] {
  if (readyNames.length === 0) return anyWithheld ? [W2.G1_SUB] : [];
  // STATE-B (d): BHD-DESK-SB-1 + BHD-DESK-SB-2. SB-2 claims nothing listed is on this
  // Mac — it renders only while that is true (no listed program downloaded or coming down).
  if (!anyWithheld) return anyOnThisMac ? [W2.SB_1] : [W2.SB_1, W2.SB_2];
  // Part D (Winner 2026-09-30, CAP): three names + "Plus {n} more." + "They all run on your
  // computer." That last sentence is only true of programs that FIT this Mac, so the cap
  // template names and counts the ready programs that fit (runnableNames, when the machine
  // is measured); {n} = that live count − 3, rendered only when n ≥ 1. With fewer than three
  // (or no measurement) the D4-1 / D4-2 naming lines stay.
  const capNames = runnableNames ?? [];
  if (capNames.length >= 3) {
    const naming = W2.INTRO_CAP(capNames[0], capNames[1], capNames[2], capNames.length - 3);
    return [naming, W2.W1B_REST];
  }
  const naming = readyNames.length === 1 ? W2.D4_1(readyNames[0]) : W2.D4_2(listJoin(readyNames));
  return [naming, W2.W1B_REST];
}

function listJoin(names: string[]): string {
  if (names.length <= 2) return names.join(" and ");
  return `${names.slice(0, -1).join(", ")}, and ${names[names.length - 1]}`;
}

export function ProgramCard({
  p,
  machineBytes,
  os,
  dim,
  runningHere = false,
  localStatus = "Not downloaded",
  onOpen,
  onCheckMachine,
  onStartChatting,
  onOpenLocal,
  notifyFixture,
}: {
  /** Review only: open this row's notify card (optionally the wired branch / its pending state). */
  notifyFixture?: { wired?: boolean; pending?: string };
  p: Program;
  machineBytes: number;
  os: string;
  dim?: boolean;
  /** G1-D1-RR: a proven local run of this program on this machine (engine running its checked file). */
  runningHere?: boolean;
  localStatus?: string;
  onOpen: (id: string) => void;
  onCheckMachine?: () => void;
  onStartChatting?: () => void;
  onOpenLocal?: (id: string) => void;
}) {
  const fit = fitOf(p, machineBytes);
  const saved = useSavedModels();
  const isSaved = saved.some(m => m.id === p.id);
  const [saveError, setSaveError] = useState(false);
  const hasLocalFile = localStatus === "Downloaded" || localStatus === "Added from a file";
  const [notify, setNotify] = useState(!!notifyFixture);
  const slot = (t: string) => applyMachineSlot(t, os);
  const identity = modelIdentity(p);

  return (
    <div className={dim ? "pcard dim" : "pcard"} data-testid="model-card" data-model-id={p.id}>
      <div className="model-card-heading"><ModelIdentity model={p}/><div>
      <h2 className="nm"><button type="button" title={identity} onClick={() => onOpen(p.id)}>{distinctModelName(p.name || identity)}</button></h2>
      <p className="model-identity hb-truncate" data-testid="model-identity" title={identity}>{identity}</p>
      </div></div>
      <p className="purp">{slot(p.purpose)}</p>
      <ModelChips program={p} />
      {fitRow(fit, os, onCheckMachine)}
      <ScanFlagLines scanFlagged={p.scanFlagged} />
      <div className="model-card-status"><span className="badge">{runningHere ? "Running locally" : isSaved && localStatus === "Not downloaded" ? "Saved" : localStatus}</span><button className="inline-link save-model" aria-pressed={isSaved} onClick={() => setSaveError(!toggleSavedModel(p))}>{isSaved ? "Saved" : "Save for later"}</button></div>
      {saveError ? <p className="quiet" role="status">Couldn’t update your saved models. Allow app storage and try again.</p> : null}
      <div className="model-actions">
        <LicenseLine licenseLabel={licenseFromMetadata(p)} />
        {runningHere ? <button className="btn sm" onClick={onStartChatting ?? (() => onOpen(p.id))}>{W2.START_CHATTING}</button> : null}
        {!runningHere && hasLocalFile ? <button className="btn sm" onClick={() => (onOpenLocal ?? onOpen)(p.id)}>Chat</button> : null}
        {!runningHere && localStatus !== "Not downloaded" && !hasLocalFile ? <button className="btn sm" onClick={() => onOpen(p.id)}>View download</button> : null}
        {readinessOf(p) === "ready" && fit.class !== "tooBig" && !runningHere && localStatus === "Not downloaded" ? (
          <button className="btn sm" aria-label={W2.DOWNLOAD_NAME(modelIdentity(p), p.fileSizeBytes ? fmtGb(p.fileSizeBytes) : null)} onClick={() => onOpen(p.id)}>{W2.ROW_DL_FILE}</button>
        ) : null}
      </div>
      {readinessOf(p) !== "ready" ? <NotifyDoor label={W2.G1_NOTIFY} open={notify} onToggle={setNotify} wired={notifyFixture?.wired} submit={notifyFixture?.wired ? async () => {} : undefined} initialPending={notifyFixture?.pending} /> : null}
    </div>
  );
}

export function Discover({
  os,
  onOpen,
  onCheckMachine,
  onStartChatting,
  onOpenLocal,
  runningProgramIds,
  downloadStates,
  fixtureNotify,
  initialView,
  initialMachine,
  initialQuery,
  onQuestions,
  onCatalog,
  topSlot,
  starterJobs,
}: {
  starterJobs?: ReactNode;
  os: string;
  onOpen: (id: string) => void;
  onCheckMachine: () => void;
  /** F2-S7 `Or answer 3 quick questions instead` → the DA-1 questionnaire. */
  onQuestions?: () => void;
  /** The shelf's own program list, once it arrives (the one-question prep reads it). */
  onCatalog?: (programs: Program[]) => void;
  /** A status block rendered under the sub-line (the one-question outcome). */
  topSlot?: ReactNode;
  /** DA-4 weak estimate (no measured machine): smaller programs are shown first. */
  estimateWeak?: boolean;
  /** Review only: render as if this search already ran. */
  initialQuery?: string;
  onStartChatting?: () => void;
  onOpenLocal?: (id: string) => void;
  /** Programs with a proven local run on this machine right now (G1-D1-RR binding). */
  runningProgramIds?: ReadonlySet<string>;
  /** BHD-DESK-SB-2 binding: programs with a download record on this Mac (any state but cancelled/failed). */
  onThisMacIds?: ReadonlySet<string>;
  downloadStates?: Record<string, string>;
  /** Review only: open one row's notify card. */
  fixtureNotify?: { id: string; wired?: boolean; pending?: string };
  /** Review fixtures (dev index) — the live route leaves these undefined. */
  initialView?: CatalogView;
  initialMachine?: MachineMemory | null;
}) {
  const features024 = useFeatures024();
  const [exactStatus, setExactStatus] = useState<string | null>(null);
  const exactGeneration = useRef(0);
  useEffect(() => () => { ++exactGeneration.current; }, []);
  const state = useCatalogStore();
  const view = initialView ?? state.view;
  const loading = initialView ? false : state.loading;
  const machine = initialMachine === undefined ? state.machine : initialMachine;
  const [q, setQ] = useState(initialQuery ?? "");
  const [searched, setSearched] = useState<string | null>(initialQuery ?? null);
  // The query the list ON SCREEN answers. A search takes seconds on the live
  // server; until it answers, the old rows must not be labelled with the new words.
  const viewQuery = initialView ? initialQuery ?? null : view?.catalog?.query ?? null;
  const [chip, setChip] = useState<Chip | null>(null);
  const [fitExplanation, setFitExplanation] = useState(false);
  const [expertOpen, setExpertOpen] = useState(false);
  const [expertLicense, setExpertLicense] = useState<string | null>(null);
  const [expertSize, setExpertSize] = useState<ExpertSize>("any");
  // I2-G1B binds the REAL catalog count (from the last unsearched list), never a hardcoded 47.
  const [baseTotal, setBaseTotal] = useState<number | null>(initialView?.catalog?.total ?? null);
  const fixture = initialView !== undefined;

  const load = async (query: string | null, force = false) => {
    await catalogStore.load(query, force);
  };
  useEffect(() => {
    if (!fixture) void catalogStore.ensureLoaded();
  }, [fixture]);
  useEffect(() => {
    if (fixture) return;
    const onPaletteSearch = (event: Event) => {
      const query = (event as CustomEvent<{ query?: string }>).detail?.query ?? "";
      setQ(query);
      setSearched(query || null);
      void load(query || null);
    };
    window.addEventListener("hb:discover-search", onPaletteSearch);
    return () => window.removeEventListener("hb:discover-search", onPaletteSearch);
  }, [fixture]);
  useEffect(() => {
    if (view?.catalog && !view.catalog.query) {
      setBaseTotal(view.catalog.total);
      onCatalog?.(view.catalog.programs);
    }
  }, [view?.catalog]);

  const machineBytes = machine?.bytes ?? 0;
  const machineGb = machine?.gb ?? 0;
  const programs = view?.catalog?.programs ?? [];
  const total = view?.catalog?.total ?? programs.length;
  const running = runningProgramIds ?? new Set<string>();
  const readyHere = programs.filter((p) => readinessOf(p) === "ready" && fitOf(p).class === "fits").length;
  const readyCount = programs.filter((p) => readinessOf(p) === "ready").length;

  const filtered = useMemo(() => {
    let list = programs;
    if (expertLicense) list = list.filter((p) => licenseFromMetadata(p) === expertLicense);
    if (chip === "chat") list = list.filter(isChat);
    if (chip === "code") list = list.filter(isCode);
    if (chip === "pictures") list = list.filter(isPictures);
    if (chip === "small") list = list.filter((p) => (p.fileSizeBytes ?? Infinity) < GB2);
    if (expertSize === "small") list = list.filter((p) => (p.fileSizeBytes ?? Infinity) < GB2);
    if (expertSize === "medium") list = list.filter((p) => (p.fileSizeBytes ?? 0) >= GB2 && (p.fileSizeBytes ?? 0) <= 4 * GB2);
    if (expertSize === "large") list = list.filter((p) => (p.fileSizeBytes ?? 0) > 4 * GB2);
    return list;
  }, [programs, chip, expertSize, expertLicense]);

  const shown = chip === "fits" ? filterFits(filtered) : filtered;

  const slot = (t: string) => applyMachineSlot(t, os);
  const chipBtn = (key: Chip, label: string) => (
    <button
      key={key}
      data-testid={`filter-${key}`}
      className="chip"
      aria-pressed={chip === key}
      disabled={programs.length === 0}
      onClick={() => setChip(chip === key ? null : key)}
    >
      {/* "no programs" only once a list has really answered empty, never while
          it is still loading or when there is no list at all (offline first run). */}
      {programs.length === 0 && view?.catalog && !loading ? `${label} · ${W2.EMPTY_CHIP}` : label}{key === "fits" && chip === "fits" ? " ✓" : ""}
    </button>
  );

  const runSearch = async () => {
    const query = q.trim();
    const gen = ++exactGeneration.current;
    if (features024.hfSearch) {
      const repo = hfRepo(query);
      if (repo) {
        setExactStatus("Checking verified files for " + repo + "…");
        try { const id = await verifiedRepoTarget(repo); if (gen === exactGeneration.current) { setExactStatus(null); onOpen(id); } }
        catch (e) { if (gen === exactGeneration.current) setExactStatus(error024(e)); }
        return;
      }
      if (looksLikeLink(query)) { setExactStatus("Paste a Hugging Face model URL or owner/repo. Dataset and Space links are not models."); return; }
    }
    setExactStatus(null);
    setSearched(query || null);
    load(query || null, true);
  };

  const card = (p: Program, dim?: boolean) => (
    <ProgramCard
      key={p.id}
      p={p}
      machineBytes={machineBytes}
      os={os}
      dim={dim}
      runningHere={running.has(p.id)}
      localStatus={downloadStates?.[p.id]}
      onOpen={onOpen}
      onCheckMachine={machine ? undefined : onCheckMachine}
      onStartChatting={onStartChatting}
      onOpenLocal={onOpenLocal}
      notifyFixture={fixtureNotify && fixtureNotify.id === p.id ? fixtureNotify : undefined}
    />
  );

  return (
    <div className="page discover-shelf">
      <h1>{W2.H1}</h1>
      {starterJobs}
      <p className="body discover-intro">Find your next model. Check what fits, then make it yours.</p>
      <p className="hero discover-summary" data-testid="catalog-summary">
        {view?.catalog ? view.error ? W2.REFRESH_FAILED(listTime(view.catalog.fetchedAt)) : slot(machineBytes ? W2.LIST_SUMMARY(readyHere, programs.length, listTime(view.catalog.fetchedAt)) : W2.LIST_SUMMARY_UNKNOWN(readyCount, programs.length, listTime(view.catalog.fetchedAt))) : W2.HERO}
        {loading && view?.catalog ? ` · ${W2.UPDATING_LIST}` : ""}
        {view?.error && view.catalog ? <> {" "}<button className="inline-link" data-testid="catalog-retry" onClick={() => load(searched, true)}>{W2.TRY_AGAIN}</button></> : null}
      </p>
      {topSlot ?? null}
      <label className="sr-only" htmlFor="model-search">{features024.hfSearch ? "Search models or paste a Hugging Face URL or repo id" : W2.SEARCH_PH}</label>
      <form className="discover-search" onSubmit={e => { e.preventDefault(); void runSearch(); }}>
      <input
        id="model-search"
        className="searchbox"
        maxLength={512}
        placeholder={features024.hfSearch ? "Search or paste huggingface.co/owner/model" : W2.SEARCH_PH}
        value={q}
        onChange={(e) => { ++exactGeneration.current; setQ(e.target.value); setExactStatus(null); }}
      />
      <button className="btn" type="submit">Search</button></form>

      {features024.hfSearch && <><p className="quiet">Pasted links open verified catalog files. Nothing downloads until you choose a file.</p>{exactStatus && <p role="status">{exactStatus}</p>}</>}
      {machine ? (
        <p className="strip">
          {slot(W2.STRIP(machineGb))} <button className="inline-link" onClick={() => setFitExplanation(true)}>{W2.STRIP_LINK}</button>
        </p>
      ) : null}

      {fitExplanation ? <Sheet title={W2.STRIP_LINK} onClose={() => setFitExplanation(false)}>
        <h2>{W2.STRIP_LINK}</h2><p className="body">{slot(W2.FIT_EXPLANATION)}</p><button className="btn-quiet" onClick={() => setFitExplanation(false)}>Close</button>
      </Sheet> : null}
      <div className="chips" role="group" aria-label="Filters">
        {chipBtn("chat", W2.CHIP_CHAT)}
        {chipBtn("code", W2.CHIP_CODE)}
        {chipBtn("pictures", W2.CHIP_PICTURES)}
        {machine ? (
          chipBtn("fits", W2.CHIP_FITS)
        ) : (
          <button className="chip" onClick={onCheckMachine}>
            {W2.MU_CHECK}
          </button>
        )}
        {chipBtn("small", W2.CHIP_SMALL)}
        <button className="chip" aria-pressed={expertOpen} onClick={() => setExpertOpen((v) => !v)}>
          {W2.CHIP_EXPERT}
        </button>
      </div>

      {expertOpen ? (
        <div className="card-plain">
          <p className="body" style={{ marginBottom: 4 }}>
            <strong>{W2.EXPERT_HEAD}</strong> {W2.EXPERT_SUB}
          </p>
          <p className="sec">{W2.EXPERT_SIZE}</p>
          <p className="dim">{W2.EXPERT_SIZE_NOTE}</p>
          <div className="filegroup">
            {(
              [
                ["any", "Any size"],
                ["small", W2.CHIP_SMALL],
                ["medium", "Medium · 2 to 8 GB"],
                ["large", "Large · over 8 GB"],
              ] as [ExpertSize, string][]
            ).map(([k, label]) => (
              <label key={k}>
                <input type="radio" name="expsize" checked={expertSize === k} onChange={() => setExpertSize(k)} /> {label}
              </label>
            ))}
          </div>
          <p className="sec">{W2.EXPERT_LICENSE}</p>
          <p className="dim">{W2.EXPERT_LICENSE_NOTE}</p>
          <div className="filegroup">
            <label><input type="radio" name="explicense" checked={!expertLicense} onChange={() => setExpertLicense(null)} /> All licenses</label>
            {licenseCounts(programs).map(([license, count]) => <label key={license}><input type="radio" name="explicense" checked={expertLicense === license} onChange={() => setExpertLicense(license)} /> {license} · {count}</label>)}
          </div>
          <p className="sec">{W2.EXPERT_FORMAT}</p>
          <p className="dim">
            {W2.EXPERT_FORMAT_NOTE} · GGUF
          </p>
          <div className="actions">
            <button className="btn sm" onClick={() => setExpertOpen(false)}>
              {W2.EXPERT_SHOW(shown.length)}
            </button>
            <button
              className="btn-quiet"
              onClick={() => {
                setExpertSize("any");
                setExpertLicense(null);
                setChip(null);
              }}
            >
              {W2.CLEAR_ALL}
            </button>
          </div>
        </div>
      ) : null}

      {loading && !view?.catalog ? <p className="body" data-testid="catalog-loading">{W2.LOADING}</p> : null}


      {view && !view.catalog ? (
        <div className="receipt">
          <div className="col">
            {view.offline ? (
              <>
                {/* No saved list yet (first run offline): never claim one. */}
                <p className="body">{W5.OFFLINE_HEAD}</p>
                <button className="btn" onClick={() => load(searched, true)}>
                  {W2.TRY_AGAIN}
                </button>
              </>
            ) : (
              <>
                {/* No list on screen: never say "here's what we have saved". */}
                <p className="body">{W2.PARTIAL_NONE}</p>
                <button className="btn" onClick={() => load(searched, true)}>
                  {W2.TRY_AGAIN}
                </button>
              </>
            )}
          </div>
        </div>
      ) : null}

      {view?.catalog && programs.length === 0 && !searched ? (
        <div className="receipt">
          <div className="col">
            <p className="body">{W2.EMPTY}</p>
            <button className="btn" onClick={() => load(null, true)}>
              {W2.EMPTY_ACTION}
            </button>
          </div>
        </div>
      ) : null}

      {view?.catalog && viewQuery && programs.length === 0 ? (
        <div className="receipt">
          <div className="col">
            <p className="hero-line">{W2.NORESULTS}</p>
            <p className="body" style={{ textAlign: "center" }}>
              {W2.NORESULTS_TRY_PREFIX}
              <button
                className="inline-link"
                onClick={() => {
                  setQ("");
                  setSearched(null);
                  load(null, true);
                }}
              >
                {W2.NORESULTS_ALL(baseTotal ?? total)}
              </button>
              {W2.NORESULTS_TRY_SUFFIX}
            </p>
          </div>
        </div>
      ) : null}

      {view?.catalog && programs.length > 0 ? (
        <>
          <p className="count">
            {machine ? W2.COUNT(shown.length, total) : W2.COUNT_ALL(total)}
            {viewQuery ? ` · ${viewQuery}` : ""}
            {chip ? (
              <>
                {" · "}
                {W2.FILTER_ON}
                {" · "}
                <button className="inline-link" onClick={() => setChip(null)}>
                  {W2.CLEAR_ALL}
                </button>
              </>
            ) : null}
          </p>
          {!machine ? (
            <p className="quiet" style={{ marginBottom: 14 }}>
              <button className="inline-link" onClick={onQuestions ?? onCheckMachine}>
                {W2.MU_WIZARD}
              </button>
            </p>
          ) : null}

          <div className="discover-results">{shown.map((p) => card(p))}</div>
          {!shown.length ? <div className="empty"><h2>No models match these filters</h2><button className="btn-quiet" onClick={() => { setChip(null); setExpertSize("any"); setExpertLicense(null); }}>Clear filters</button></div> : null}

          {viewQuery ? <p className="quiet matched">{W2.MATCHED(viewQuery)}</p> : null}


        </>
      ) : null}
    </div>
  );
}
