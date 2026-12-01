import { useEffect, useRef, useState } from 'react';
import { confirmSharedHandoff } from '../cluster/confirmed-handoff';
import { api, type Program, type ServeCheck } from '../lib/bridge';
import { catalogStore } from '../lib/catalog-store';
import { desktopRunConfirmationLine, planChatConfirmation, type DesktopRunPlanResult } from '../lib/desktop-run-capability';
import { aboutGb, fmtGb } from '../lib/format';
import { friendlyRepoName } from '../lib/friendly-name';
import { plainFile } from '../lib/model-access';
import { fitOf } from '../lib/fit';
import { W2 } from '../lib/locks-w2w5';
import { applyMachineSlot } from '../lib/strings';
import { recommendedChatTarget, RECOMMENDED_CHAT_REPO } from '../w2/discovery-search';
import { Frame } from './Frame';
import { FirstChatDownload } from './FirstChatDownload';
import { ModelPreparation } from './screens';
import { prepProgram, type PrepOutcome } from './prep';
import { nonChatModel } from '../lib/chat-model';
import { NonChatModelNotice } from '../w2/NonChatModelNotice';
import { describeHandoffFailure, planAnswerDegraded } from '../lib/download-gates';
import { automaticRuntime, nativeMlxPlan, runtimeNoteVisible, textChatPlan, prepareMlx, cancelMlx, type RuntimeChoice, type MlxProgress } from '../lib/automatic-runtime';

/** Website targets pin a file; in-app selection may ask the planner for a default. */
export type ChatTarget = {
  model: string;
  repo: string;
  file?: string;
  sha256?: string;
  sizeBytes?: number;
  variant?: string;
  runtime?: 'gguf' | 'mlx';
  files?: { path: string; sha256?: string; sizeBytes?: number }[];
  source?: 'deeplink';
  /** The owner and name the pressed card showed (catalog display fields). When the file that downloads comes from
   * another upload, the page says so under the real repo (fable-app-walk P1-4). The card's repo, file and size
   * let the page tell a different file or size apart too (fable-app-deep-eval 8). */
  shownAs?: { uploader: string; name: string; repo?: string; file?: string; sizeBytes?: number };
};

/** One line when the file that downloads is not the one the card showed: another repo, another file or another
 * size. Null when they match. `actual` is what this page resolved (repo, file path, file size). */
export function substitutedCopyLine(target: Pick<ChatTarget, 'repo' | 'shownAs'>, actual: { repo?: string; file?: string; sizeBytes?: number } = {}): string | null {
  const shown = target.shownAs;
  if (!shown) return null;
  const repo = actual.repo || target.repo;
  const owner = repo.split('/')[0] ?? '';
  const name = repo.split('/').pop() ?? '';
  const sameRepo = shown.repo ? shown.repo.toLowerCase() === repo.toLowerCase()
    : owner.toLowerCase() === shown.uploader.toLowerCase() && name.toLowerCase() === shown.name.toLowerCase();
  const sameFile = !shown.file || !actual.file || shown.file === actual.file;
  const sameSize = !shown.sizeBytes || !actual.sizeBytes || shown.sizeBytes === actual.sizeBytes;
  return sameRepo && sameFile && sameSize ? null : `Using a checked copy from ${owner}, same model.`;
}

const EXACT_FILE = 'GGUF: using the exact file you chose.';

/** 2 s / 5 s / 10 s between the bounded automatic re-checks. */
export const HANDOFF_RETRY_DELAYS_MS: readonly number[] = [2000, 5000, 10000];

/** Native catalog reads already retry busy/5xx answers (catalog.rs); don't multiply them. */
function nativeRetriedStatus(reason: unknown): boolean {
  const text = (reason instanceof Error ? reason.message : typeof reason === 'string' ? reason : '').trim();
  return /^status 5\d\d$/.test(text);
}

/** Name the signed pick so it never reads the same as the linked model (Qwen3 0.6B and 4B are both "Qwen 3"). */
export function signedPickName(pickRepo: string, linkedRepo: string): string {
  const friendly = friendlyRepoName(pickRepo) || pickRepo;
  return friendly === (friendlyRepoName(linkedRepo) || linkedRepo) ? pickRepo.split('/').pop() || pickRepo : friendly;
}

/** Delivery is navigation only. Both entry paths confirm the same fresh plan. */
export function ChatHandoff({ target, onReady, onBrowse, onDetails, retryDelaysMs = HANDOFF_RETRY_DELAYS_MS, preconfirmed = false, purpose }: {
  target: ChatTarget; onReady: (id: string, actual?: ChatTarget) => void; onBrowse: () => void; onDetails?: () => void;
  /**
   * The person already confirmed this exact download on the screen that sent
   * them here (Ask Tug's "Set it up"). Every check below still runs: identity,
   * pinned SHA-256 and size, memory fit, chat support and verified bytes. Only
   * when all of them pass does the download start without a second button;
   * otherwise this screen shows the reason and its own buttons as usual.
   */
  preconfirmed?: boolean;
  purpose?: "build";
  /** Bounded automatic re-checks after a transient failure (timeout, degraded answer). */
  retryDelaysMs?: readonly number[];
}) {
  const [program, setProgram] = useState<Program | null>(null);
  const [check, setCheck] = useState<ServeCheck | null>(null);
  const pinnedFiles = target.files?.length ? target.files : null;
  const unsupportedLink = target.runtime === 'mlx' || (pinnedFiles?.length ?? 0) > 1;
  const primaryPin = pinnedFiles?.find(row => row.path === target.file)
    ?? (!target.file && pinnedFiles?.length === 1 ? pinnedFiles[0] : undefined);
  const expectedSha = target.sha256 ?? primaryPin?.sha256;
  const expectedSize = target.sizeBytes ?? primaryPin?.sizeBytes;
  const [path, setPath] = useState(target.file ?? pinnedFiles?.[0]?.path ?? '');
  const [memory, setMemory] = useState(0);
  const [osFamily, setOsFamily] = useState('other');
  const [plan, setPlan] = useState<DesktopRunPlanResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [preparing, setPreparing] = useState(false);
  const [outcome, setOutcome] = useState<PrepOutcome | null>(null);
  const [starterLoading, setStarterLoading] = useState(false);
  const [starterTarget, setStarterTarget] = useState<ChatTarget | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [runtimeChoice, setRuntimeChoice] = useState<RuntimeChoice | null>(null);
  const [mlxProgress, setMlxProgress] = useState<MlxProgress | null>(null);
  const automaticMlx = runtimeChoice?.runtime === 'mlx';
  const planningRequest = useRef(0);
  useEffect(() => {
    const request = ++planningRequest.current;
    setLoading(true); setPlan(null); setError(null); setProgram(null); setCheck(null);
    const runCheck = async () => {
      // A plan lookup resolves an off-page ID without replacing the search page.
      const [answer, machine] = await Promise.all([api.serveCheck(target.model, () => {}), api.machineMemory()]);
      // An answer built from a failed server read is not a decision: it can
      // drop the identity or carry not-ready gates for a ready model.
      if (!answer.sourcePlan || planAnswerDegraded(answer.sourcePlan)) throw new Error('plan_temporarily_unavailable');
      if (answer.artifactId !== target.model || answer.program?.repo !== target.repo) throw new Error('identity_changed');
      // A non-chat task has its own destination. It must never enter the chat
      // planner or turn a safetensors selection into a misleading identity error.
      const plannerTarget = path ? {
        model: target.model,
        repo: target.repo,
        file: path,
        sha256: expectedSha,
        variant: target.variant,
        runtime: target.runtime,
      } : null;
      const candidate = !unsupportedLink ? await automaticRuntime(target.repo,answer.sourcePlan) : null;
      const explicitFile = !!target.file || !!pinnedFiles?.length || !!target.sha256 || target.runtime === 'gguf';
      const runtime = explicitFile && candidate ? { ...candidate, runtime:'gguf' as const, explanation:EXACT_FILE } : candidate;
      const chatPlan = textChatPlan(answer.sourcePlan,runtime);
      const nativeTextMode = chatPlan !== answer.sourcePlan && (!target.file || target.file === runtime?.textChatProof?.file);
      const result = (!nativeTextMode && nonChatModel(answer.program)) || unsupportedLink ? null
        : nativeMlxPlan(runtime) ?? await planChatConfirmation({ downloadPlan: chatPlan, machineBytes: machine.bytes, target: plannerTarget });
      if (request !== planningRequest.current) return;
      setRuntimeChoice(runtime);
      catalogStore.rememberProgram(answer.program);
      setProgram(answer.program); setCheck(answer); setMemory(machine.bytes);
      setOsFamily(machine.osFamily);
      setPath(target.file ?? pinnedFiles?.[0]?.path ?? String(result?.selection?.path ?? answer.defaultFile?.path ?? ''));
      if (expectedSha && result?.selection && String(result.selection.sha256).toLowerCase() !== expectedSha.toLowerCase()) {
        throw new Error('pinned_sha_mismatch');
      }
      if (expectedSize && result?.selection && Number(result.selection.sizeBytes) !== expectedSize) throw new Error('pinned_size_mismatch');
      setPlan(result);
    };
    // A website link is often the first request after a cold start: re-check
    // a bounded number of times on a transient failure before asking the
    // person to. A server status the native read already retried is final.
    const checkWithRetry = async () => {
      for (let retry = 0; ; ++retry) {
        try { await runCheck(); return; }
        catch (reason) {
          if (request !== planningRequest.current || retry >= retryDelaysMs.length
            || !describeHandoffFailure(reason).transient || nativeRetriedStatus(reason)) throw reason;
          await new Promise(resolve => setTimeout(resolve, retryDelaysMs[retry]));
          if (request !== planningRequest.current) return;
        }
      }
    };
    void checkWithRetry().catch((reason: unknown) => {
      if (request !== planningRequest.current) return;
      setError(describeHandoffFailure(reason).message);
    }).finally(() => { if (request === planningRequest.current) setLoading(false); });
    return () => { planningRequest.current += 1; };
  }, [target.model, target.repo, target.file, expectedSha, expectedSize, target.runtime, target.variant, pinnedFiles, unsupportedLink, attempt, retryDelaysMs]);
  const changeFile = async (file: string) => {
    const request = ++planningRequest.current;
    setPath(file); setPlan(null); setError(null); setLoading(true);
    const choice: RuntimeChoice = { runtime: 'gguf', explanation: EXACT_FILE,
      textChatProof: runtimeChoice?.textChatProof?.file === file ? runtimeChoice.textChatProof : null };
    setRuntimeChoice(choice);
    try {
      const result = await planChatConfirmation({ downloadPlan: textChatPlan(check!.sourcePlan!,choice), machineBytes: memory, target: { ...target, file } });
      if (request === planningRequest.current) setPlan(result);
    } catch { if (request === planningRequest.current) setError('This file could not be checked. Try again.'); }
    finally { if (request === planningRequest.current) setLoading(false); }
  };
  const start = async () => {
    if (!program || !plan?.selection || preparing || loading || error || unsupportedLink || oversized || nonChat) return;
    if (plan.status === 'ready_local') { onReady(String(plan.selection.libraryModelId)); return; }
    if (!['ready_to_download', 'ready_across_computers'].includes(plan.status) || plan.selection.path !== path) return;
    setPreparing(true); setOutcome(null);
    if (automaticMlx && runtimeChoice?.key) {
      const owner = planningRequest.current;
      try {
        const id = await prepareMlx(runtimeChoice.key, value => { if (owner === planningRequest.current) setMlxProgress(value); });
        if (owner === planningRequest.current) onReady(id);
        return;
      } catch {
        if (owner !== planningRequest.current) return;
        setRuntimeChoice({ runtime: 'gguf', explanation: 'GGUF: MLX setup could not finish; using the checked fallback.' });
      }
    }
    const pin = expectedSha ?? String(plan.selection.sha256);
    setOutcome(await prepProgram(program, 'chat', memory, String(plan.selection.path), {
      repo: target.repo, sha256: pin, sizeBytes: Number(plan.selection.sizeBytes),
    }));
  };
  const file = check?.files.find(f => f.path === path);
  const fit = automaticMlx && runtimeChoice.fit ? runtimeChoice.fit : fitOf(file ?? (!path ? check?.defaultFile ?? program : null), memory);
  const oversized = plan?.status !== 'ready_across_computers' && (
    fit.class === 'tooBig'
    || (!['streams', 'cluster'].includes(fit.class)
      && !!fit.needsBytes && memory > 0 && fit.needsBytes > memory));
  const nativeTextMode = !!check?.sourcePlan && textChatPlan(check.sourcePlan,runtimeChoice) !== check.sourcePlan
    && (!target.file || target.file === runtimeChoice?.textChatProof?.file);
  const nonChat = nativeTextMode ? null : program ? nonChatModel(program) : null;
  const incompleteDownload = !automaticMlx && check && !check.downloadReady && check.reasonCodes.some(reason => ['incomplete-manifest', 'unverified-bytes'].includes(reason));
  const autoStarted = useRef(false);
  useEffect(() => {
    if (!preconfirmed || autoStarted.current || preparing) return;
    if (target.shownAs && (!target.file || !expectedSize || !expectedSha || !/^[0-9a-f]{64}$/i.test(expectedSha))) return;
    if (loading || error || oversized || nonChat || unsupportedLink || incompleteDownload || !plan?.selection) return;
    if (['ready_to_download', 'ready_across_computers'].includes(plan.status) && plan.selection.path !== path) return;
    // A local-model confirmation does not authorize a peer download.
    if (!['ready_to_download', 'ready_local'].includes(plan.status)) return;
    autoStarted.current = true;
    void start();
  }); // eslint-disable-line react-hooks/exhaustive-deps
  if (preparing && automaticMlx) return <Frame tag="MODEL PREPARATION"><h1>Getting your model ready</h1>
    <p role="status">{mlxProgress?.state === 'checking' ? 'Checking model files…' : 'Downloading model files…'}</p>
    {mlxProgress ? <progress aria-label="Model download" max={mlxProgress.bytesTotal} value={mlxProgress.bytesDone} /> : null}
    <details className="expert"><summary>Details</summary><p className="quiet">{runtimeChoice.explanation}</p></details>
    <button className="btn-quiet" onClick={() => { ++planningRequest.current; void cancelMlx().finally(onBrowse); }}>Choose another model</button>
  </Frame>;
  if (preparing && purpose === "build") return outcome
    ? <FirstChatDownload purpose="build" outcome={outcome} onReady={id => { if (plan?.status === "ready_across_computers") confirmSharedHandoff(id); onReady(id); }} onRetry={() => { setPreparing(false); setAttempt(a => a + 1); }} />
    : <p role="status">Checking this coding model...</p>;
  if (preparing) return <ModelPreparation program={program} outcome={outcome} onReady={id => {
    if (plan?.status === 'ready_across_computers') confirmSharedHandoff(id);
    onReady(id);
  }} onBrowse={onBrowse}
    onRetry={() => { setPreparing(false); setAttempt(a => a + 1); }} />;
  const chooseStarter = async () => {
    if (starterLoading) return;
    setStarterLoading(true);
    try { setStarterTarget(await recommendedChatTarget()); }
    catch { setError('The recommended model could not be checked. Try again when connected.'); }
    finally { setStarterLoading(false); }
  };
  if (starterTarget) return <ChatHandoff key={starterTarget.model} target={starterTarget} onReady={(id, actual) => onReady(id, actual ?? starterTarget)} onBrowse={onBrowse} purpose={purpose} />;
  const pinError = error?.includes('Review the model page.') === true;
  // A file the person picked here is their own choice, not a substitution: compare only while the card's file is shown.
  const ownPick = !!path && !!target.file && path !== target.file;
  const copyLine = substitutedCopyLine(target, ownPick ? { repo: program?.repo } : { repo: program?.repo, file: path || undefined, sizeBytes: file?.sizeBytes || undefined });
  // "The exact file you chose" only when it is the exact file the card showed.
  const runtimeLine = copyLine && runtimeChoice?.explanation === EXACT_FILE ? 'GGUF: using the checked file and built-in runtime.' : runtimeChoice?.explanation;
  // novice-journey-20261110: one plain headline, the fit, one primary action. File names, fingerprints and
  // engine notes stay one click down under "File details" for the people who want them.
  const friendly = friendlyRepoName(program?.repo ?? target.repo) || target.repo;
  const plainSize = file?.sizeBytes ? plainFile(path, fmtGb(file.sizeBytes)) : null;
  const ready = ['ready_to_download', 'ready_across_computers', 'ready_local'].includes(plan?.status ?? '');
  const unsupportedCard = target.shownAs && plan?.status === 'unsupported';
  const canTryStarter = !loading && !error && target.repo !== RECOMMENDED_CHAT_REPO && (oversized || nonChat || unsupportedLink || unsupportedCard);
  return <Frame><div className="chat-handoff">
    <h1>{purpose === "build" && !unsupportedLink && !nonChat ? "Checking this coding model" : unsupportedLink || nonChat ? `${friendly} can’t open here yet` : `Chat with ${friendly}`}</h1>
    <p className="quiet" data-testid="chat-target">{target.repo}</p>
    {copyLine ? <p className="quiet" data-testid="chat-target-copy">{copyLine}</p> : null}
    {target.source === 'deeplink' ? <p className="quiet">Opened from a model link.</p> : null}
    {plainSize && !pinnedFiles ? <p className="body" data-testid="chat-target-plain">{`${plainSize} download`}</p> : null}
    {!loading && oversized && fit.needsBytes && memory > 0 ? (
      <p className="fitrow" data-testid="open-memory-warning">
        {applyMachineSlot(
          `Needs about ${Math.max(1, Math.round(fit.needsBytes / 1024 ** 3))} GB of memory to run. This ${osFamily === "windows" ? "PC" : osFamily === "linux" ? "device" : "Mac"} has ${Math.round(memory / 1024 ** 3)} GB.`,
          osFamily,
        )}
      </p>
    ) : !loading && fit.needsBytes && memory > 0 && !oversized && plan?.status !== 'ready_across_computers' ? (
      <p className="fitrow" data-testid="open-memory-warning">{applyMachineSlot(W2.FIT_SENTENCE(aboutGb(fit.needsBytes), Math.round(memory / 1024 ** 3), ['fits', 'tight'].includes(fit.class) ? W2.FITS_VERDICT : 'Fit not established'), osFamily)}</p>
    ) : null}
    {!loading && nonChat && program ? <NonChatModelNotice program={program} /> : null}
    {nativeTextMode ? <p className="quiet">Text chat only. Image input is not supported here.</p> : null}
    {!nonChat ? <p role="status">{loading ? 'Checking this model on this computer…' : error ?? (unsupportedLink
        ? 'This app cannot download this selection yet. Start with the recommended chat model instead, or browse for another one.'
        : incompleteDownload && !ready ? 'A complete model download has not been verified. Choose another model or check again later.'
          : plan?.status === 'ready_local' ? 'This model is already on this computer. Its files will be checked before loading.'
            : target.runtime === 'mlx' ? 'This model will be checked on this computer before you download anything.'
              : desktopRunConfirmationLine(plan))}</p> : null}
    {ready && !error && !oversized && plan?.selection ? <p className="quiet" data-testid="chat-checked-line">{applyMachineSlot('Checked file, ready to run on this Mac.', osFamily)}</p> : null}
    {canTryStarter ? <button className="btn" disabled={starterLoading} onClick={() => { void chooseStarter(); }}>{starterLoading ? 'Checking starter…' : oversized ? 'Choose the smaller Qwen chat model' : 'Choose the recommended Qwen chat model'}</button> : null}
    {ready && !loading && !error && !oversized && !nonChat && ['ready_to_download', 'ready_across_computers'].includes(plan?.status ?? '') ? <button className="btn" onClick={() => { void start(); }}>{plan?.status === 'ready_across_computers' ? 'Download and chat using paired computers' : purpose === 'build' ? 'Get it and build' : 'Download and chat'}</button> : null}
    {ready && !loading && !error && !oversized && !nonChat && plan?.status === 'ready_local' ? <button className="btn" onClick={() => { void start(); }}>{purpose === "build" ? "Load and build" : "Load and chat"}</button> : null}
    {!loading && pinError ? <button className="btn" onClick={() => { void api.openUrl(`https://huggingbay.xyz/artifact/${encodeURIComponent(target.model)}`); }}>View model page</button> : null}
    {!loading && !unsupportedLink && !pinError && !ready ? <button className={canTryStarter ? "btn-quiet" : "btn"} onClick={() => setAttempt(a => a + 1)}>Check again</button> : null}
    {!nonChat && !oversized && ready ? <p className="quiet">Chats are saved on this computer.</p> : null}
    <button className="btn-quiet" onClick={onBrowse}>Browse models</button>
    <details className="expert" data-testid="chat-file-details"><summary>File details</summary>
      {target.variant ? <p className="quiet">Variant: {target.variant}</p> : null}
      {pinnedFiles ? <ul className="quiet" style={{ color: "var(--hb-text-2)" }} data-testid="chat-target-files">
        {pinnedFiles.map(row => <li key={row.path} style={{ overflowWrap: 'anywhere' }}>
          {row.path}{row.sizeBytes ? ` · ${fmtGb(row.sizeBytes)}` : file?.path === row.path && file.sizeBytes ? ` · ${fmtGb(file.sizeBytes)}` : ''}
          {row.sha256 ? ` · SHA-256 ${row.sha256}` : ''}
        </li>)}
      </ul> : path ? <p className="quiet" style={{ overflowWrap: 'anywhere' }} data-testid="chat-target-file">
        {automaticMlx ? `MLX · ${fmtGb(runtimeChoice.sizeBytes ?? 0)} download` : <>{path}{file?.sizeBytes ? ` · ${fmtGb(file.sizeBytes)}` : ''}</>}
      </p> : null}
      {plan?.selection && runtimeNoteVisible(osFamily) ? <p className="quiet" data-runtime-choice>{runtimeLine ?? (plan.status === 'ready_local' ? 'MLX: using the verified installed snapshot.' : 'GGUF: using the checked file and built-in runtime.')}</p> : null}
      {ready && !error && !oversized && plan?.selection ? <p className="quiet" style={{ overflowWrap: 'anywhere' }}>{automaticMlx || plan.status === 'ready_local' ? 'Snapshot SHA-256' : 'SHA-256'}: {String(automaticMlx ? runtimeChoice.sha256 : plan.selection.sha256)}</p> : null}
      {!loading && !nonChat && !unsupportedLink && check && !target.file && !pinnedFiles?.length && (check.files.some(f => /\.gguf$/i.test(f.path)) || plan?.status === 'ready_local') ? <label>Other file versions <select style={{ maxWidth: "100%" }} aria-label="Chat file" value={path} onChange={e => { void changeFile(e.target.value); }}>
        {automaticMlx ? <option value={path}>MLX (automatic)</option> : null}
        {plan?.status === 'ready_local' ? <option value={path}>{path} (installed MLX)</option> : null}
        {check.files.filter(f => /\.gguf$/i.test(f.path)).map(f => <option key={f.path} value={f.path}>{f.path}</option>)}
      </select></label> : null}
      {!loading && !unsupportedLink && !pinError && ready ? <button className="btn-quiet" onClick={() => setAttempt(a => a + 1)}>Check again</button> : null}
      {onDetails ? <button className="btn-quiet" onClick={onDetails}>View file details</button> : null}
    </details>
  </div></Frame>;
}
