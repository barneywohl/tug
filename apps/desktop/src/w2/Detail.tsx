import { stateLine } from "./DownloadsSurface";
import { smallerSibling } from "./RunAnythingDiscover";
import { ModelIdentity } from "../components/ModelIdentity";
import { localModelBoundary } from "../lib/resource-boundary";
import { useSavedModels, toggleSavedModel } from "../lib/saved-models";
import { VerifiedFiles } from "./VerifiedFiles";
import { OpenPath } from "./OpenPath";
import { qualityWords } from "../lib/model-access";
import type { ChatTarget } from "../w1/ChatHandoff";
import { useFeatures024 } from "../lib/desktop024";
/** Model detail uses a fresh resolved plan when supplied; downloads always require a tap. */
import { useEffect, useMemo, useState, useRef } from "react";
import { W2 } from "../lib/locks-w2w5";
import { api, type Job, type Preflight, type Program, type ProgramFile, type ServeCheck, modelIdentity, readinessOf } from "../lib/bridge";
import { ModelChips } from "./ModelChips";
import { exactFileFit } from "../lib/fit";
import { aboutGb, fmtGb } from "../lib/format";
import { applyMachineSlot } from "../lib/strings";
import { fitRow, isChat } from "./Discover";
import { FileLabels } from "../lib/LabelLines";
import { labelsForStart, licenseFromMetadata } from "../lib/labels";
import { plainDownloadError } from "../lib/downloadErrors";
import { RUN_ANYTHING_CAPABILITY } from "../lib/convergence";
import { planChatConfirmation, type DesktopRunPlanResult } from "../lib/desktop-run-capability";
import { RunCapabilityHint } from "./RunCapabilityHint";
import { WillItRunPanel } from "./WillItRunPanel";
import { nonChatModel } from "../lib/chat-model";
import { NonChatModelNotice } from "./NonChatModelNotice";
import { automaticRuntime, bindRuntimeChoice, nativeMlxPlan, runtimeNoteVisible, publicChatSource, textChatPlan, prepareMlx, cancelMlx, type RuntimeChoice, type MlxProgress } from '../lib/automatic-runtime';

type ServeState =
  | { kind: "idle" }
  | { kind: "pending"; phases: string[] }
  | { kind: "answered"; check: ServeCheck }
  | { kind: "unreachable"; error: string };

export type DetailFixture = {
  serve?: ServeState;
  preflight?: Preflight | null;
  job?: Job | null;
  chosen?: ProgramFile | null;
  /** Review only: show the I2-G4B inversion regardless of the constant. */
  g4b?: boolean;
};

export function Detail({
  program,
  programs,
  machineBytes,
  os,
  existingJob,
  libraryModelId,
  runningHere = false,
  onBack,
  onSeeFits,
  onCheckMachine,
  onStartChatting,
  onDownloadStarted,
  onOpenRail,
  onOpenProgram,
  onOpenTarget,
  fixture,
  onPlan,
  initialCheck,
}: {
  onPlan?: (check: ServeCheck) => void;
  /** A freshly resolved off-page plan. Rendering it does not start a download. */
  initialCheck?: ServeCheck;
  program: Program;
  programs: Program[];
  machineBytes: number;
  os: string;
  existingJob: Job | null;
  libraryModelId?: string | null;
  /** G1-D1-RR: the engine is running this program's checked file right now. */
  runningHere?: boolean;
  onBack: () => void;
  onSeeFits: () => void;
  onCheckMachine: () => void;
  onStartChatting: (modelId?: string) => void;
  onDownloadStarted: (job: Job) => void;
  onOpenRail: (jobId: string) => void;
  /** Open another program's detail (the rescue, when its own check must decide). */
  onOpenProgram?: (id: string) => void;
  /** Open the checked chat handoff for an exact pinned file (the bundled open alternative). */
  onOpenTarget?: (target: ChatTarget) => void;
  fixture?: DetailFixture;
}) {
  const saved = useSavedModels();
  const [saveError, setSaveError] = useState(false);
  const slot = (t: string) => applyMachineSlot(t, os);
  const features024 = useFeatures024();
  const [serve, setServe] = useState<ServeState>(fixture?.serve ?? (initialCheck ? { kind: "answered", check: initialCheck } : { kind: "idle" }));
  const [preflight, setPreflight] = useState<Preflight | null>(fixture?.preflight ?? null);
  const [chosen, setChosen] = useState<ProgramFile | null>(fixture?.chosen ?? null);
  const [busy, setBusy] = useState(false);
  const [startError, setStartError] = useState<string | null>(null);
  const [runPlan, setRunPlan] = useState<DesktopRunPlanResult | null>(null);
  const [runtimeAnswer, setRuntimeChoice] = useState<RuntimeChoice | null>(null);
  const [mlxProgress, setMlxProgress] = useState<MlxProgress | null>(null);
  const [preparedMlx, setPreparedMlx] = useState<string | null>(null);
  const ownsDownload = useRef(false);
  const job = fixture?.job === undefined ? existingJob : fixture.job;
  const check = serve.kind === "answered" ? serve.check : null;
  const runtimeChoice = runtimeAnswer && check?.sourcePlan ? bindRuntimeChoice(runtimeAnswer,check.sourcePlan,program.repo) : null;
  const runtimePending = !fixture && !chosen && !!check?.sourcePlan && publicChatSource(check.sourcePlan,program.repo) && !runtimeAnswer;
  const nativeTextMode = !!check?.sourcePlan && textChatPlan(check.sourcePlan,runtimeChoice) !== check.sourcePlan
    && (!chosen || (chosen.path === runtimeChoice?.textChatProof?.file && chosen.sha256 === runtimeChoice.textChatProof.sha256));
  const nonChat = nativeTextMode ? null : nonChatModel(program);

  const runServeCheck = async () => {
    setServe({ kind: "pending", phases: [] });
    try {
      const check = await api.serveCheck(program.id, (phase) =>
        setServe((s) => (s.kind === "pending" ? { kind: "pending", phases: [...s.phases, phase] } : s)),
      );
      onPlan?.(check);
      setServe({ kind: "answered", check });
      if (RUN_ANYTHING_CAPABILITY && check.sourcePlan && !nonChat) {
        try {
          setRunPlan(await planChatConfirmation({ downloadPlan: check.sourcePlan, machineBytes }));
        } catch {
          setRunPlan(null);
        }
      } else {
        setRunPlan(null);
      }
      return check;
    } catch (e) {
      setServe({ kind: "unreachable", error: String(e) });
    }
  };


  const file: ProgramFile | null = chosen ?? check?.defaultFile ?? null;
  const autoMlx = !chosen && runtimeChoice?.runtime === 'mlx' && !!nativeMlxPlan(runtimeChoice);
  const chatModelId = runtimePending ? null : autoMlx ? preparedMlx : libraryModelId;
  const sizeBytes = (autoMlx ? runtimeChoice.sizeBytes : file ? file.sizeBytes : program.fileSizeBytes) ?? null;
  const sizeStr = sizeBytes ? fmtGb(sizeBytes) : null;
  const fingerprintLess = !!check && !!file && !file.sha256;
  // Keep a core-positive fit only for a known file under this detail's explicit machine limit.
  const fitRowSource = file ?? program;
  const fitBytes = file ? file.sizeBytes : program.fileSizeBytes;
  const fit = autoMlx && runtimeChoice.fit ? runtimeChoice.fit : exactFileFit(fitRowSource, fitBytes, machineBytes);
  const downloadLabel = W2.DOWNLOAD_NAME(modelIdentity(program), sizeStr);
  useEffect(() => {
    if (fixture || chosen || !check || check.artifactId !== program.id) return;
    const plan = check.sourcePlan;
    if (!plan || [plan, plan.artifact, plan.serve].some(value => {
      const p = value as Record<string, unknown> | undefined;
      return p?.executionPolicy === 'blocked' || p?.authorityMode === 'private-download-only'
        || [p?.stale,p?.degraded,p?.partial,p?.unconfirmed].includes(true);
    })) return;
    let alive = true;
    setRuntimeChoice(null);
    void automaticRuntime(program.repo,plan).then(choice => { if (alive) setRuntimeChoice(choice); });
    return () => { alive = false; };
  }, [fixture, chosen, check, program.id, program.repo]);
  useEffect(() => () => { if (ownsDownload.current) { ownsDownload.current = false; void cancelMlx(); } }, []);
  useEffect(() => { if (chosen && ownsDownload.current) { ownsDownload.current = false; void cancelMlx(); } }, [chosen]);

  // Native MLX authority applies to its own pinned closure; catalog readiness
  // continues to govern GGUF files.
  useEffect(() => {
    if (fixture && fixture.preflight !== undefined) return;
    if (sizeBytes) {
      let active = true;
      setPreflight(null);
      api.diskPreflight(sizeBytes).then(room => { if (active) setPreflight(room); }).catch(() => {});
      return () => { active = false; };
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sizeBytes]);

  // Lighter rescue (F3-S2 / slow line): the largest fitting chat program that isn't this one.
  const rescue = useMemo(() => {
    if (!machineBytes) return null;
    return (
      programs
        .filter((p) => p.id !== program.id && isChat(p) && exactFileFit(p, p.fileSizeBytes, machineBytes).class === "fits")
        .sort((a, b) => (b.fileSizeBytes ?? 0) - (a.fileSizeBytes ?? 0))[0] ?? null
    );
  }, [programs, program.id, machineBytes]);

  const startDownload = async (newVersion = false) => {
    if (busy || runtimePending || !sizeBytes || (!autoMlx && (check?.state ?? readinessOf(program)) !== "ready") || fit.class === "tooBig") return;
    setBusy(true);
    setStartError(null);
    try {
      const answer = check ?? await runServeCheck();
      if (autoMlx && runtimeChoice.key && !newVersion) {
        ownsDownload.current = true;
        try {
          const id = await prepareMlx(runtimeChoice.key, value => { if (ownsDownload.current) setMlxProgress(value); });
          if (ownsDownload.current) setPreparedMlx(id);
          return;
        } catch {
          if (!ownsDownload.current) return;
          setRuntimeChoice({ runtime: 'gguf', explanation: 'GGUF: MLX setup could not finish; using the checked fallback.' });
          if (!answer?.downloadReady) throw new Error('Setup did not finish, and no checked fallback file is available for this model.');
        } finally { ownsDownload.current = false; }
      }
      const selected = chosen ?? answer?.defaultFile;
      if (answer?.state !== "ready" || !selected?.downloadUrl || !selected.sizeBytes || exactFileFit(selected, selected.sizeBytes, machineBytes).class === "tooBig") return;
      const room = await api.diskPreflight(selected.sizeBytes);
      setPreflight(room);
      if (room && !room.ok) return;
      const j = await api.downloads.start({
        programId: program.id, name: program.name,
        fileName: selected.path.split("/").pop() || selected.path,
        url: selected.downloadUrl, expectedSha256: selected.sha256,
        expectedSize: selected.sizeBytes || null, newVersion,
        ...labelsForStart({ ...program, licenseLabel: answer.licenseLabel ?? program.licenseLabel }, selected.scanFlagged),
      });
      onDownloadStarted(j);
    } catch (e) {
      setStartError(String(e));
    } finally { setBusy(false); }
  };

  // S0 (AB-1, SUPERSEDES the full-window receipt): the file present + CHECKED → a quiet
  // card in normal flow under the fit row (W2-001 + C-C2). D-redownload: its
  // "Download it again anyway" starts the download on click. The core rehashes a
  // file that is still there and downloads fresh when the file is gone.

  const checkedNow = job?.state === "ready" && job.check?.verdict === "matched";
  const newVersionAvailable = checkedNow && !!file?.sha256 && !!job && job.expectedSha256 !== file.sha256;
  const inFlight = !!job && job.state !== "ready";
  const currentReadiness = check?.state ?? readinessOf(program);
  const downloadReady = !!check && check.state === "ready" && !!file;
  const withheld = currentReadiness !== "ready";
  // D3: the program can actually be obtained or run here — only then a fit dot.
  const obtainable = checkedNow || downloadReady;
  const readyToChat = checkedNow && !newVersionAvailable;

  // ---- the one true state (renders first, under the title) --------------
  let state: JSX.Element;
  if (runtimePending) {
    state = <p role="status">Checking how to run this model on your computer…</p>;
  } else if (fit.class === "tooBig") {
    const sibling = smallerSibling(program, programs);
    state = <><button className="btn-quiet" onClick={onSeeFits}>{slot(W2.SEE_FIT)}</button>{sibling && sibling.fileSizeBytes && onOpenProgram ? <p><button className="link" onClick={() => onOpenProgram(sibling.id)}>Get {sibling.name} instead; {fmtGb(sibling.fileSizeBytes)}, fits this {os === "macos" ? "Mac" : os === "windows" ? "PC" : "computer"}</button></p> : null}</>;
  } else if (autoMlx) {
    state = preparedMlx ? <p className="state">Model files checked. Ready for text chat.</p>
      : <button className="btn" data-testid="model-download" aria-label={downloadLabel} disabled={busy} onClick={() => startDownload(false)}>{W2.S1_DL}</button>;
  } else if (checkedNow && job) {
    state =
      newVersionAvailable && sizeStr ? (
        <>
          <p className="hero-line">{W2.UPDATE_HEAD(sizeStr)}</p>
          <p className="sub">{W2.UPDATE_SUB}</p>
          <button className="btn" disabled={busy} aria-label={`${W2.UPDATE_BTN(sizeStr)}, ${modelIdentity(program)}`} onClick={() => startDownload(true)}>
            {W2.UPDATE_BTN(sizeStr)}
          </button>
        </>
      ) : (
        <>
          {runningHere ? (
            <p className="state live">
              <span className="dotg">●</span> {slot(W2.G1_RUNNING)}
            </p>
          ) : null}
          <div className="receipt-card">
            <p className="hero-line">{slot(W2.CHECKED)}</p>
            <p className="limit">{W2.CHECKED_LIMIT}</p>
            <div>
              <button className="btn-quiet" disabled={busy} onClick={() => { void startDownload(false); }}>
                {W2.S0_AGAIN}
              </button>
            </div>
          </div>
        </>
      );
  } else if (inFlight && job) {
    state = (
      <>
        <p className="hero-line">{stateLine(job)}</p>
        <button className="btn" onClick={() => onOpenRail(job.id)}>
          See progress →
        </button>
      </>
    );
  } else if (serve.kind === "idle") {
    state = readinessOf(program) === "ready" ? <button className="btn" data-testid="model-download" aria-label={downloadLabel} disabled={busy} onClick={() => startDownload(false)}>{W2.S1_DL}</button> : <></>;
  } else if (serve.kind === "pending") {
    state = (
      <>
        {/* AB-3: the phase list is the hero; the greyed Download is a skeleton strip, never a live-looking button. */}
        <p className="hero-line" role="status" aria-live="polite">
          {W2.SERVE_PENDING}
        </p>
        <div role="status" aria-live="polite"><ul className="phases" aria-label={W2.SERVE_PENDING}>
          {serve.phases.map((p) => (
            <li key={p} aria-busy={p.startsWith("Busy; trying again")}>
              {p}
              {p.startsWith("Busy; trying again") ? (
                <span className="phase-busy" aria-hidden="true">…</span>
              ) : (
                <>… <span className="check">✓</span></>
              )}
            </li>
          ))}
        </ul></div>
        <div className="skeleton-strip" aria-hidden="true">
          {sizeStr ? W2.PREFLIGHT_BTN(sizeStr) : W2.S1_DL}
        </div>
        <p className="quiet">{W2.SERVE_NOTHING}</p>
      </>
    );
  } else if (serve.kind === "unreachable") {
    // W2-002: named cause, intactness, one real next step.
    const error = serve.error.replace(/^Error:\s*/, "").trim();
    const failureLine = error === "status 503"
      ? "The server is busy. Try again in a moment."
      : error === "status 404" ? W2.SERVE_FAILED : "We couldn’t check this download. Try again.";
    state = (
      <>
        <p className="hero-line">{failureLine}</p>
        <p className="sub">{W2.SERVE_FAILED_INTACT}</p>
        <button className="btn" onClick={runServeCheck}>
          {W2.TRY_AGAIN}
        </button>
        <div>
          <button className="btn-quiet" onClick={onSeeFits}>
            {slot(W2.SEE_FIT)}
          </button>
        </div>
      </>
    );
  } else if (withheld) {
    state = <><p role="status">This download isn’t ready yet. We need a checked file before it can start.</p><button className="btn-quiet" onClick={runServeCheck}>Check files again</button>
      {!nonChat ? <OpenPath program={program} programs={programs} memoryBytes={machineBytes} os={os} onOpenProgram={onOpenProgram} onOpenTarget={onOpenTarget} /> : null}</>;
  } else if (downloadReady && check && file) {
    state = (
      <>
        {fit.class === "unknown" ? <p className="meta">{W2.UNKNOWN_FIT}</p> : null}
        {preflight && !preflight.ok && sizeStr ? (
          <>
            {/* F3-S5 / F4-S1: the escape REPLACES the CTA; the button never arms. */}
            <p className="hero-line">{slot(W2.DISKSHORT(sizeStr, fmtGb(preflight.freeBytes)))}</p>
            <button className="btn skeleton" disabled aria-disabled="true">
              {W2.S1_DL}
            </button>
            <p className="quiet">{slot(W2.S1_NOROOM)}</p>
            {rescue && rescue.fileSizeBytes ? (
              <button className="btn-quiet" onClick={onSeeFits}>
                {slot(W2.S1_RESCUE(rescue.name, fmtGb(rescue.fileSizeBytes)))}
              </button>
            ) : (
              <button className="btn-quiet" onClick={onSeeFits}>
                {W2.DISKSHORT_ACTION}
              </button>
            )}
          </>
        ) : (
          <>
            {preflight && sizeStr ? (
              <p className="hero-line">
                {slot(preflight.plenty ? W2.PREFLIGHT_OK(program.name, sizeStr, fmtGb(preflight.freeBytes)) : W2.PREFLIGHT_OK_ROOM(program.name, sizeStr, fmtGb(preflight.freeBytes)))}
              </p>
            ) : null}
            {preflight && fit.class === "fits" && !nonChat ? (
              <p className="pf-ticks">
                {/* The lock's text ticks, coloured as ticks (words unchanged). */}
                {slot(W2.PREFLIGHT_TICKS)
                  .split("✓")
                  .map((part, i) =>
                    i === 0 ? (
                      part
                    ) : (
                      <span key={i}>
                        <span className="tick">✓</span>
                        {part}
                      </span>
                    ),
                  )}
              </p>
            ) : null}
            {!fingerprintLess ? <p className="sub">{W2.PROMISE}</p> : null}
            <RunCapabilityHint plan={runPlan} />
            <button className="btn" disabled={busy || !file.downloadUrl || !sizeBytes} data-testid="model-download" aria-label={downloadLabel} onClick={() => startDownload(false)}>
              {W2.S1_DL}
            </button>
            {!sizeBytes ? <p role="status">Size unknown; choose a file with a published size under Other files.</p> : <p className="quiet">{preflight ? W2.PREFLIGHT_QUIET : W2.APPEARS}</p>}
          </>
        )}
      </>
    );
  } else {
    state = <></>;
  }

  return (
    <div className="page detail">
      <button className="back" onClick={onBack}>
        ‹ {W2.H1}
      </button>
      <div className="model-identity-heading"><ModelIdentity model={program}/><div><h1 className="hb-truncate" title={modelIdentity(program)}>{modelIdentity(program).split("/").pop()}</h1>
      <p className="model-identity hb-truncate" data-testid="model-identity" title={modelIdentity(program)}>{modelIdentity(program)}</p></div></div>
      <div className="detail-layout"><div className="detail-overview">
      <h2>Overview</h2>
      <div className="detail-stats"><div><span>Download size</span><strong>{sizeStr ?? 'Not yet known'}</strong></div><div><span>Memory needed</span><strong>{fit.needsBytes ? `About ${aboutGb(fit.needsBytes)} GB` : serve.kind === 'pending' ? 'Checking…' : 'Unknown'}</strong></div><div><span>Format</span><strong>{autoMlx ? 'MLX' : file?.format ?? (serve.kind === 'pending' ? 'Checking…' : 'Unknown')}</strong></div></div>
      {!autoMlx && file?.format?.toLowerCase() === "gguf" ? (
        <WillItRunPanel
          modelKey={program.id}
          path={job?.finalPath ?? file.path}
          fileSizeBytes={sizeBytes}
          enabled={!nonChat}
        />
      ) : null}
      {features024.hfSearch && check && !autoMlx && <VerifiedFiles check={check} />}
      {fit.class === "tooBig" && fit.needsBytes && machineBytes > 0 ? (
        <p className="fitrow" data-testid="model-too-big">
          {applyMachineSlot(
            `Needs about ${Math.max(1, Math.round(fit.needsBytes / 1024 ** 3))} GB of memory to run. This Mac has ${Math.round(machineBytes / 1024 ** 3)} GB.`,
            os,
          )}
        </p>
      ) : (
        <ModelChips checking={serve.kind === "pending"} program={{ ...program, readiness: autoMlx ? 'ready' : currentReadiness, downloadReadyHint: autoMlx || currentReadiness === "ready", fit: nonChat ? undefined : fit, fileSizeBytes: sizeBytes }} />
      )}

      {runtimeChoice && runtimeNoteVisible(os) ? <details className="expert"><summary>Details</summary><p className="quiet" data-runtime-choice>{chosen ? 'GGUF: using the exact file you chose.' : runtimeChoice.explanation}</p></details> : null}
      {nativeTextMode ? <p className="quiet">Text chat only. Image input is not supported here.</p> : null}
      {busy && autoMlx ? <p role="status">Leaving stops this download. Parts are kept.</p> : null}
      {busy && mlxProgress ? <p role="status">{mlxProgress.state === 'checking' ? 'Checking model files…' : `Downloading ${fmtGb(mlxProgress.bytesDone)} of ${fmtGb(mlxProgress.bytesTotal)}…`}</p> : null}
      {startError ? <p role="alert" className="quiet">{plainDownloadError(startError)}</p> : null}
      {/* AB frames: what it is, quietly, right under the name. */}
      {nonChat ? <NonChatModelNotice program={program} /> : <p className="detail-purpose">{slot(program.purpose)}</p>}

      <div className="fit-group">
          {!nonChat && fit.class !== "tooBig" ? fitRow(fit, os, machineBytes ? undefined : onCheckMachine) : sizeStr ? <p className="meta">Download file: {sizeStr}</p> : null}
          {file ? (
            <p className="fit-caption hb-truncate" title={file.path}>
              {qualityWords(file.path) ? <span data-testid="plain-file">{qualityWords(file.path)} · </span> : null}
              {file.path.split("/").pop()}
              {fit.class === "fits" && !nonChat ? ` · ${W2.RAIL_VERSION}` : ""}
            </p>
          ) : null}
      </div>

      {/* Licence + scan LABELS (founder display policy / SF-1): information only, on
          their own lines, never fused with the fit or the check; nothing here decides
          whether the Download button exists. */}
      <div className="labels-group">
        <FileLabels licenseLabel={check?.licenseLabel ?? licenseFromMetadata(program)} scanFlagged={program.scanFlagged || file?.scanFlagged} />
      </div>

      {/* The one true state (D3) */}


      {fit.class !== "tooBig" ? (
        <>
          {!nonChat ? <p className="purp not-fact">{W2.NOT_FACT}</p> : null}
          {readyToChat && isChat(program) ? (
            <>
              <div className="tryrail">
                <div className="tl">{W2.TRY_LABEL}</div>
                <span className="prompt">{W2.TRY_1}</span>
                <span className="prompt">{W2.TRY_2}</span>
              </div>
              <p className="meta">{W2.TRY_LINE}</p>
            </>
          ) : null}

          {/* 4 · the download — only once there is one to talk about */}
          {obtainable && file ? (
            <>
              <p className="sec">{W2.ABOUT_DL}</p>
              {!fingerprintLess && !checkedNow ? <p className="explain">{W2.RUNKIT}</p> : null}
              {isChat(program) ? <p className="meta">{W2.L4}</p> : null}
              {file.sha256 ? (
                <details className="expert">
                  <summary>{W2.FINGERPRINT_LINK}</summary>
                  <p className="mono" style={{ margin: "8px 0" }}>
                    {file.sha256}
                  </p>
                  <p className="mono quiet">sha256sum {file.path.split("/").pop()}</p>
                  {checkedNow ? (
                    <button className="btn-quiet" onClick={() => job && api.downloads.recheck(job.id).then(() => onOpenRail(job.id))}>
                      {W2.VERIFY_AGAIN}
                    </button>
                  ) : null}
                </details>
              ) : null}
            </>
          ) : null}
        </>
      ) : null}
      {/* Keep the closed expert picker available to recover from an oversized selection. */}
      {obtainable && file && check && !checkedNow && check.files.filter((f) => f.format.toLowerCase() === "gguf").length > 1 ? (
        <details className="expert">
          <summary>{W2.FILEPICK}</summary>
          <div className="filegroup">
            {check.files
              .filter((f) => f.format.toLowerCase() === "gguf")
              .map((f) => (
                <label key={f.path}>
                  <input type="radio" name="file" checked={(file?.path ?? "") === f.path} onChange={() => { setChosen(f); setPreparedMlx(null); }} /> {f.path} · {fmtGb(f.sizeBytes)}
                  {check.defaultFile?.path === f.path ? ` · ${W2.FILEPICK_DEFAULT}` : ""}
                </label>
              ))}
          </div>
          <p className="dim">{W2.EXPERT_FORMAT_NOTE}</p>
        </details>
      ) : null}
      </div><aside className="detail-download-panel" aria-label="Download model">
        <span className={`badge ${checkedNow ? 'ok' : inFlight ? 'accent' : ''}`}>{checkedNow ? 'Downloaded · verified' : chatModelId ? 'Downloaded' : job?.state === 'checking' ? 'Verifying' : job && ['failed', 'mismatch', 'checkFailed', 'partialVanished', 'diskFull', 'stalled', 'checkUnavailable', 'unwatched'].includes(job.state) ? 'Needs attention' : job?.state === 'cancelled' ? 'Cancelled' : job?.state === 'offline' ? 'Offline' : job?.state === 'paused' ? 'Paused' : inFlight ? 'Downloading' : saved.some(p => p.id === program.id) ? 'Saved' : 'Not downloaded'}</span>
        <h2>{sizeStr ?? 'Download'}</h2>
        <p className="quiet" data-testid="resource-boundary">{localModelBoundary({ diskBytes: sizeBytes, freeBytes: preflight?.freeBytes, memoryBytes: fit.needsBytes, machineBytes })}</p>
        <section className="state-block">{state}</section>
      {chatModelId && !nonChat && fit.class !== "tooBig" ? <button className="btn" data-testid="model-chat" onClick={() => onStartChatting(chatModelId)}>{W2.CHAT_BUTTON}</button> : null}
        <button className="btn-quiet" aria-pressed={saved.some(p => p.id === program.id)} onClick={() => { try { toggleSavedModel(program); setSaveError(false); } catch { setSaveError(true); } }}>{saved.some(p => p.id === program.id) ? 'Saved for later ✓' : 'Save for later'}</button>
        {saveError ? <p role="alert">Couldn’t save this model. Try again.</p> : null}
        <p className="quiet">Downloads need a connection. Supported downloaded models can run on this computer offline.</p>
      </aside></div>
    </div>
  );
}
