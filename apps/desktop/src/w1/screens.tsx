/** First-run views. Flow state lives in FirstRun; download state comes from the native job. */
import { useState } from "react";
import { Frame } from "./Frame";
import { W1, applyMachineSlot } from "../lib/strings";
import type { MachineProbe, ProbeStepName } from "../lib/tauri";
import { modelIdentity, readinessOf, type Program } from "../lib/bridge";
import { fmtGb } from "../lib/format";
import { licenseFromMetadata } from "../lib/labels";
import { LicenseLine } from "../lib/LabelLines";
import { ModelChips } from "../w2/ModelChips";
import { PrepStatus } from "./PrepStatus";
import { FirstChatDownload } from "./FirstChatDownload";
import type { PrepOutcome } from "./prep";
import shipMark from "../assets/ship-mark.png";
import { nonChatModel } from "../lib/chat-model";
import { describeNetFailure } from "../lib/net-errors";
import { RetryButton } from "../components/RetryButton";

const slot = (t: string, os: string) => applyMachineSlot(t, os);

/* ------------------------------------------------------------------ Welcome */
export function Welcome({
  os,
  onCheck,
  toast,
  privacyCard,
  onSeeFullList,
}: {
  os: string;
  onCheck: () => void;
  toast?: React.ReactNode;
  /**
   * The first-run privacy card renders at BOTH gates (BHD-DESK-GC-1):
   *   "open"   → W3-J4 byte-identical: G2-1 verbatim (with its tail) + quiet `See the full list`;
   *   "closed" → the slim card: the four-things sentence, NO `That’s the whole list.`
   *              (W3-J3 rule) + quiet `See the full list` (opens the W3-J3 screen).
   * `[Check this Mac]` stays the only button (one primary action per screen).
   */
  privacyCard?: "open" | "closed";
  onSeeFullList?: () => void;
}) {
  return (
    <Frame
      tag={privacyCard === "open" ? "FIRST-RUN · WELCOME · W3-J4" : privacyCard === "closed" ? "FIRST-RUN · WELCOME · GC-1" : "FIRST-RUN · WELCOME"}
      toast={toast}
    >
      {/* The app's own mark, pixel-faithful (never restyled) — the Mac welcome convention. */}
      <img className="welcome-mark" src={shipMark} alt="" aria-hidden="true" />
      <h1>{W1.W1_1}</h1>
      <p className="sub">{W1.W1_2}</p>
      <p className="body">{slot(W1.W1_3, os)}</p>
      <button className="btn" onClick={onCheck}>
        {slot(W1.W1_4, os)}
      </button>
      <p className="quiet">{W1.W1_5}</p>
      {privacyCard ? (
        <div className="privacy-card">
          <p>Chats are saved on this computer.</p>
          <button className="inline-link" onClick={onSeeFullList}>
            See what the app sends
          </button>
        </div>
      ) : null}
    </Frame>
  );
}

/* ----------------------------------------------------------------- Checking */
export function Checking({
  os,
  done,
  showEscape,
  onSkip,
  offline,
}: {
  os: string;
  done: Record<ProbeStepName, boolean>;
  showEscape: boolean;
  onSkip: () => void;
  offline?: boolean;
}) {
  const row = (label: string, isDone: boolean) => (
    <div className={isDone ? undefined : "pending"}>
      {label} {isDone ? <span className="check">{W1.CHECK}</span> : null}
    </div>
  );
  return (
    <Frame tag={showEscape ? "FIRST-RUN · CHECKING · 10s ESCAPE" : "FIRST-RUN · CHECKING"}>
      <h1>{slot(W1.W2_1, os)}</h1>
      <p className="sub">{W1.W2_2}</p>
      <div className="steps">
        {row(W1.W2_3, done.memory)}
        {row(W1.W2_4, done.chip)}
        {row(W1.W2_5, done.fit)}
      </div>
      <p className="quiet">{W1.W2_6}</p>
      {/* BHD-DESK-CHK-1 — the probe is local (no network step in runProbe). */}
      <p className="quiet">{slot(W1.W2_CHK, os)}</p>
      {offline ? <p className="quiet">{slot(W1.W2_8, os)}</p> : null}
      {showEscape ? (
        <p className="quiet">
          {W1.W2_7_PREFIX}
          <button className="inline-link" onClick={onSkip}>
            {W1.W2_7_ACTION}
          </button>
        </p>
      ) : null}
    </Frame>
  );
}

/* ------------------------------------------------------------------- Result */
export function Result({
  os,
  probe,
  onContinue,
  initialOpen = false,
}: {
  os: string;
  probe: MachineProbe;
  onContinue: () => void;
  /** Review only: start with `What did you check?` expanded (BHD-DESK-W35-1). */
  initialOpen?: boolean;
}) {
  const [open, setOpen] = useState(initialOpen);
  const gb = probe.memoryGb;
  const tag = probe.weak
    ? "FIRST-RUN · RESULT · ≤8 GB"
    : !probe.gpuLibsPresent
      ? "FIRST-RUN · RESULT · MISSING LIBS"
      : "FIRST-RUN · RESULT";
  return (
    <Frame tag={tag}>
      <h1>{slot(W1.W3_1(gb), os)}</h1>
      <p className="body">{W1.W3_2}</p>
      {probe.weak ? <p className="body">{slot(W1.W3_7, os)}</p> : null}
      {/* W3-8. `Show me how` expands DA-21 only when `[Install {piece}]` can trigger a
          REAL install step — this build has none, so the door is withheld (no fake door). */}
      {!probe.gpuLibsPresent ? <p className="body">{slot(W1.W3_8, os)}</p> : null}
      <p className="quiet">{W1.W3_3}</p>
      <div>
        <button className="disclosure" onClick={() => setOpen((v) => !v)}>
          {W1.W3_4}
        </button>
      </div>
      {open ? <p className="disclosure-body">{slot(W1.W3_5, os)}</p> : null}
      <div>
        <button className="btn" onClick={onContinue}>
          {W1.W3_6}
        </button>
      </div>
    </Frame>
  );
}

/* -------------------------------------------------------------- OneQuestion */
export function OneQuestion({
  os,
  weak,
  onPick,
  downloadReady = false,
  program,
  loading = false,
}: {
  os: string;
  weak: boolean;
  onPick: (choice: "chat" | "writing" | "browse") => void;
  /**
   * BHD-DESK-WQ5-1 binding: the pick for Chat / Writing is KNOWN download-ready
   * (the cached, not-stale program list's candidate reports downloadReady). Only
   * then does `starts its download` hold; otherwise WQ-5b (true either way —
   * w1/prep.ts) renders in the same slot. Never under `Just looking around`.
   */
  downloadReady?: boolean;
  program?: Program | null;
  loading?: boolean;
}) {
  const consent = program !== undefined ? program ? readinessOf(program) === "ready" ? W1.WQ5_1 : W1.ONEQ_WITHHELD(modelIdentity(program)) : loading ? "Getting the model list…" : "No model found for this choice." : downloadReady ? W1.WQ5_1 : W1.WQ_5B;
  return (
    <Frame tag={downloadReady ? "FIRST-RUN · ONE QUESTION · WQ5-1" : "FIRST-RUN · ONE QUESTION"}>
      <h1>{W1.WQ_1}</h1>
      <div className="cards stacked">
        <button className="card" disabled={program === null} onClick={() => onPick("chat")}>
          <div className="t">{W1.WQ_2_T}</div>
          <div className="d">{W1.WQ_2_D}</div>
          {program ? <ModelChoiceLabel program={program} /> : null}
        </button>
        <button className="card" disabled={program === null} onClick={() => onPick("writing")}>
          <div className="t">{W1.WQ_3_T}</div>
          <div className="d">{W1.WQ_3_D}</div>
          {program ? <ModelChoiceLabel program={program} /> : null}
        </button>
        <button className="card" onClick={() => onPick("browse")}>
          <div className="t">{W1.WQ_4_T}</div>
          <div className="d">{W1.WQ_4_D}</div>
        </button>
      </div>
      <p className="quiet">{consent}</p>
      {weak ? <p className="quiet">{slot(W1.WQW_5, os)}</p> : null}
    </Frame>
  );
}

export function ModelChoiceLabel({ program }: { program: Program }) {
  return <div className="choice-model mono">{modelIdentity(program)} · {program.fileSizeBytes ? fmtGb(program.fileSizeBytes) : "Size unknown"} · <LicenseLine licenseLabel={licenseFromMetadata(program)} /></div>;
}
export function StarterChoice({ program, loading, onDownload, onBrowse, onRetry, error = null, offline = false, os = "macos" }: {
  program: Program | null; loading: boolean; onDownload: () => void; onBrowse: () => void; onRetry: () => Promise<unknown> | void;
  /** The catalog's last error (net.rs text), shown as what failed + next step. */
  error?: string | null; offline?: boolean; os?: string;
}) {
  const failure = !program && !loading && error ? describeNetFailure(error, offline) : null;
  return <Frame>
    <h1>Your starter chat model</h1>
    {program ? <>
      <ModelChoiceLabel program={program} />
      <p className="body">{slot("A small chat candidate selected using this Mac’s memory estimate.", os)}</p>
      <button className="btn" onClick={onDownload}>Download and start chatting</button>
      {readinessOf(program) !== 'ready' ? <p className="quiet">The app will check availability before downloading.</p> : null}
      <p className="quiet">Chat opens when the download is ready.</p>
    </> : <><p role="status" aria-live="polite">{loading ? 'Finding a small chat candidate…'
        : failure ? failure.what : slot('No starter chat model is available for this Mac right now.', os)}</p>
      {failure ? <p className="quiet" data-testid="starter-next-step">{failure.next}</p> : null}
      {/* Always rendered (disabled while checking) so "Browse models" never moves under the pointer. */}
      <RetryButton busy={loading} onRetry={onRetry} /></>}
    <button className="btn-quiet" onClick={onBrowse}>Browse models</button>
  </Frame>;
}
export function ModelPreparation({ program, outcome, onBrowse, onReady, onRetry, onChat, notice = null, alternative = null }: {program: Program | null; outcome: PrepOutcome | null; onBrowse: () => void; onReady?: (modelId: string) => void; onRetry?: () => Promise<unknown> | void; onChat?: (modelId: string) => void;
  /** Says which models were skipped as not downloadable. */
  notice?: string | null;
  /** A different model that is ready to download right now. */
  alternative?: { label: string; onPick: () => void } | null}) {
  const unsupported = program ? nonChatModel(program) : null;
  return <Frame>
    <h1>Your chat model</h1>
    {program ? <><ModelChoiceLabel program={program} />{!onReady && outcome?.kind === "withheld" ? <ModelChips program={program} /> : null}</> : null}
    {notice ? <p className="quiet" data-testid="prep-skipped">{notice}</p> : null}
    {unsupported ? <p role="status">{unsupported.limitation}</p> : outcome ? onReady ? <FirstChatDownload outcome={outcome} onReady={onReady} onRetry={onRetry} alternative={alternative} /> : <PrepStatus outcome={outcome} onChat={onChat} /> : <p role="status">Checking this model…</p>}
    <button className="btn-quiet" onClick={onBrowse}>Keep looking around</button>
  </Frame>;
}

/* --------------------------------------------------------------- Probe-fail */
export function ProbeFail({
  os,
  onWizard,
  onSkip,
}: {
  os: string;
  onWizard: () => void;
  onSkip: () => void;
}) {
  return (
    <Frame tag="FIRST-RUN · CHECK FAILED">
      <h1>{slot(W1.W2A_1, os)}</h1>
      <p className="body">{W1.W2A_2}</p>
      <button className="btn" onClick={onWizard}>
        {W1.W2A_3}
      </button>
      <div>
        <button className="btn-quiet" onClick={onSkip}>
          {W1.W2A_4}
        </button>
      </div>
    </Frame>
  );
}

/* ----------------------------------------------------------------- Reinstall */
export function Reinstall({
  n,
  stale,
  onOpenLibrary,
  onSecondary,
}: {
  n: number;
  stale?: boolean;
  onOpenLibrary: () => void;
  onSecondary: () => void;
}) {
  return (
    <Frame
      tag={stale ? "FIRST-RUN · REINSTALL · PROFILE STALE" : "FIRST-RUN · REINSTALL"}
    >
      <p className="body">{W1.W5_1(n)}</p>
      {stale ? <p className="quiet">{W1.W5_STALE_QUIET}</p> : null}
      <button className="btn" onClick={onOpenLibrary}>
        {W1.W5_2}
      </button>
      <div>
        <button className="btn-quiet" onClick={onSecondary}>
          {stale ? W1.W5_STALE_ACTION : W1.W5_3}
        </button>
      </div>
    </Frame>
  );
}

/* ------------------------------------------------------------------- Doors */
export function WrongOs({ onGetInstaller }: { onGetInstaller: () => void }) {
  return (
    <Frame tag="INSTALLER · WRONG OS">
      <h1>{W1.WR_1}</h1>
      <p className="body">{W1.WR_2}</p>
      <button className="btn" onClick={onGetInstaller}>
        {W1.WR_3}
      </button>
      <p className="quiet">{W1.PLATFORM_STATEMENT}</p>
    </Frame>
  );
}

export function LinuxDoor({ onBrowse }: { onBrowse: () => void }) {
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  return (
    <Frame tag="INSTALLER · LINUX">
      <h1>{W1.WRC_1}</h1>
      <p className="body">{W1.PLATFORM_STATEMENT}</p>
      <pre className="cli-install mono"><code>{W1.CLI_INSTALL_COMMAND}</code></pre>
      <button className="btn-quiet" onClick={() => { void navigator.clipboard.writeText(W1.CLI_INSTALL_COMMAND).then(() => { setCopied(true); setCopyFailed(false); }).catch(() => setCopyFailed(true)); }}>{copied ? "Copied" : "Copy install command"}</button>
      {copyFailed ? <p role="status">Couldn’t copy. Select the command above to copy it.</p> : null}
      <button className="btn" onClick={onBrowse}>
        {W1.WRC_3}
      </button>
    </Frame>
  );
}

export function Integrity() {
  return (
    <Frame tag="INSTALLER · INTEGRITY CHECK FAILED">
      <h1>{W1.WI_1}</h1>
      <p className="body">{W1.WI_2}</p>
      <p className="quiet">{W1.WI_3}</p>
    </Frame>
  );
}

export function Chromebook({
  onBrowse,
  onGetApp,
}: {
  onBrowse: () => void;
  onGetApp: () => void;
}) {
  return (
    <Frame tag="INSTALLER · CHROMEBOOK">
      <h1>{W1.CB_1}</h1>
      <p className="quiet">{W1.PLATFORM_STATEMENT}</p>
      <p className="body">{W1.CB_2}</p>
      <button className="btn" onClick={onBrowse}>
        {W1.CB_3}
      </button>
      <div>
        <button className="btn-quiet" onClick={onGetApp}>
          {W1.CB_4}
        </button>
      </div>
    </Frame>
  );
}

export function AgedOut({
  onBrowse,
  onLearnMore,
}: {
  onBrowse: () => void;
  onLearnMore: () => void;
}) {
  return (
    <Frame tag="FIRST-LAUNCH · AGED-OUT OS">
      <h1>{W1.AGE_1}</h1>
      <p className="body">{W1.AGE_2}</p>
      <button className="btn" onClick={onBrowse}>
        {W1.AGE_3}
      </button>
      <button className="btn-quiet" onClick={onLearnMore}>
        {W1.AGE_4}
      </button>
    </Frame>
  );
}

/* --------------------------------------------------- Inherited (referenced) */
export function MachineUnknown({
  onCheck,
  onWizard,
}: {
  onCheck: () => void;
  onWizard: () => void;
}) {
  return (
    <Frame tag="F2-S7 · MACHINE UNKNOWN · INHERITED">
      <h1>{W1.MU_1}</h1>
      <p className="body">{W1.MU_2}</p>
      <button className="btn" onClick={onCheck}>
        {W1.MU_3}
      </button>
      <div>
        <button className="btn-quiet" onClick={onWizard}>
          {W1.MU_4}
        </button>
      </div>
    </Frame>
  );
}

export function NothingFits({
  onSaveShortlist,
  onBrowse,
}: {
  onSaveShortlist: () => void;
  onBrowse: () => void;
}) {
  return (
    <Frame tag="F11(h) · NOTHING FITS · INHERITED">
      <p className="fit">
        <span className="x">✕</span>
        {W1.NF_1.slice(1)}
      </p>
      <p className="fit">{W1.NF_2}</p>
      <button className="btn" onClick={onSaveShortlist}>
        {W1.NF_3}
      </button>
      <div>
        <button className="btn-quiet" onClick={onBrowse}>
          {W1.NF_4}
        </button>
      </div>
    </Frame>
  );
}

export function Oom({
  onUseLighter,
  onRetry,
}: {
  onUseLighter: () => void;
  onRetry: () => void;
}) {
  return (
    <Frame tag="F11(g) · OOM RECOVERY · INHERITED">
      <h1>{W1.OOM_1}</h1>
      <p className="body">{W1.OOM_2}</p>
      <button className="btn" onClick={onUseLighter}>
        {W1.OOM_3}
      </button>
      <div>
        <button className="btn-quiet" onClick={onRetry}>
          {W1.OOM_4}
        </button>
      </div>
      <p className="quiet">{W1.OOM_5}</p>
    </Frame>
  );
}

export function QuantFallback({
  onDownloadLighter,
  onForceFull,
}: {
  onDownloadLighter: () => void;
  onForceFull: () => void;
}) {
  return (
    <Frame tag="F11(f) · QUANT FALLBACK · INHERITED">
      <p className="fit">
        <span className="x">✕</span>
        {W1.QF_1.slice(1)}
      </p>
      <p className="fit">{W1.QF_2}</p>
      <button className="btn" onClick={onDownloadLighter}>
        {W1.QF_3}
      </button>
      <div>
        <button className="btn-quiet" onClick={onForceFull}>
          {W1.QF_4}
        </button>
      </div>
    </Frame>
  );
}
