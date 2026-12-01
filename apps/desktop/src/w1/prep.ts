import { RUN_ANYTHING_CAPABILITY } from "../lib/convergence";
import { planChatConfirmation } from "../lib/desktop-run-capability";
import { isStarterChat } from "../lib/chat-model";
/**
 * Starter selection and download preparation. Every start uses the live serve
 * decision, exact GGUF file, measured fit, disk preflight and catalog checksum.
 * First-run and URL handoffs pin a filename and retry in place. Legacy Discover
 * choices can still remember a withheld default-file prep for the next launch.
 */
import { labelsForStart } from "../lib/labels";
import { api, readinessOf, type Job, type Program } from "../lib/bridge";
import { catalogStore } from "../lib/catalog-store";
import { fitOf } from "../lib/fit";
import { firstRunFits } from "./first-run-fit";
import { describePrepFailure, shouldTryAnotherModel } from "../lib/download-gates";

export type PrepChoice = "chat" | "writing";

export type PrepOutcome =
  | { kind: "started"; program: Program; job: Job }
  | { kind: "withheld"; program: Program }
  | { kind: "noRoom"; program: Program }
  | { kind: "none" }
  | { kind: "failed"; program: Program | null; error: string; reasonCodes?: string[] };

const PREPARATION_STORAGE_SLOT = "hb.pendingPrep.v1";

type Pending = { program: Program; choice: PrepChoice; at: number; physicalMemoryBytes?: number };
const CHOICE_KEY = "hb.oneqChoice.v1";

/** The one-question tap hands its choice to Discover (this session only). */
export function handChoiceToDiscover(choice: PrepChoice) {
  try {
    window.sessionStorage.setItem(CHOICE_KEY, choice);
  } catch {
    /* no storage: the tap still enters Discover; nothing is claimed */
  }
}

/** Discover takes the handed-over choice exactly once. */
export function takeHandedChoice(): PrepChoice | null {
  try {
    const c = window.sessionStorage.getItem(CHOICE_KEY);
    window.sessionStorage.removeItem(CHOICE_KEY);
    return c === "chat" || c === "writing" ? c : null;
  } catch {
    return null;
  }
}

function readPending(): Pending | null {
  try {
    const raw = window.localStorage.getItem(PREPARATION_STORAGE_SLOT);
    return raw ? (JSON.parse(raw) as Pending) : null;
  } catch {
    return null;
  }
}

function writePending(p: Pending | null) {
  try {
    if (p) window.localStorage.setItem(PREPARATION_STORAGE_SLOT, JSON.stringify(p));
    else window.localStorage.removeItem(PREPARATION_STORAGE_SLOT);
  } catch {
    /* storage unavailable: the pending prep simply isn't remembered */
  }
}

/** Publishers' own GGUF builds (not community re-quantizations). */
const OFFICIAL_OWNERS = new Set(["qwen", "google", "meta-llama", "microsoft", "mistralai", "ggml-org", "huggingfacetb",
  "ibm-granite", "allenai", "deepseek-ai", "liquidai", "nvidia", "tiiuae", "openai"]);
export const isOfficialBuild = (p: Pick<Program, "owner" | "repo">) =>
  OFFICIAL_OWNERS.has(String(p.owner || p.repo?.split("/")[0] || "").toLowerCase());

/**
 * Starter candidates in preference order: download-ready now, then the
 * publisher's own build, then size. Licence information is a label only. First run walks this
 * list when a pick turns out not to be downloadable.
 */
export function rankCandidates(programs: Program[], _choice: PrepChoice, preference: "smallest" | "largest-ready" = "smallest"): Program[] {
  const chat = programs.filter(isStarterChat);
  const pool = chat.filter((p) => {
    const c = fitOf(p).class;
    if (preference === "largest-ready") return c === "fits" && readinessOf(p) === "ready";
    return c === "fits" || c === "unknown";
  });
  const size = (p: Program) => p.fileSizeBytes ?? (preference === "smallest" ? Number.MAX_SAFE_INTEGER : 0);
  return pool.sort((a, b) => Number(readinessOf(b) === "ready") - Number(readinessOf(a) === "ready")
    || Number(isOfficialBuild(b)) - Number(isOfficialBuild(a))
    || (preference === "smallest" ? size(a) - size(b) : size(b) - size(a)));
}

/** Shared recommendation for Discover and first run. Both choices use a chat model. */
export function pickCandidate(programs: Program[], choice: PrepChoice, preference: "smallest" | "largest-ready" = "smallest"): Program | null {
  return rankCandidates(programs, choice, preference)[0] ?? null;
}

/**
 * Prepare candidates in order until one is not blocked for good (server gates,
 * unsupported, too big). At most `limit` tries; returns the last outcome and the
 * candidates skipped on the way, so the screen can name them.
 */
export async function prepFirstAvailable(list: Program[], prepare: (p: Program) => Promise<PrepOutcome>,
  onTry: (p: Program) => void = () => {}, limit = 3): Promise<{ program: Program; outcome: PrepOutcome; skipped: Program[] } | null> {
  const tries = list.slice(0, limit);
  const skipped: Program[] = [];
  for (const [i, program] of tries.entries()) {
    onTry(program);
    const outcome = await prepare(program);
    const permanent = outcome.kind === "withheld"
      || (outcome.kind === "failed" && shouldTryAnotherModel(describePrepFailure(outcome.error, outcome.reasonCodes)));
    if (!permanent || i === tries.length - 1) return { program, outcome, skipped };
    skipped.push(program);
  }
  return null;
}

/** Start (or defer) the prep for a real program. */
export async function prepProgram(program: Program, choice: PrepChoice, physicalMemoryBytes?: number, filePath?: string, confirmed?: { repo: string; sha256: string; sizeBytes: number }): Promise<PrepOutcome> {
  const explicitlySelected = !!filePath || !!confirmed;
  let clusterApproved = false;
  try {
    const check = await api.serveCheck(program.id, () => {});
    if (check.artifactId !== program.id) return { kind: "failed", program, error: "model_identity_mismatch" };
    if (confirmed || RUN_ANYTHING_CAPABILITY) {
      if (!check.sourcePlan) return { kind: "failed", program, error: "chat_evidence_missing" };
      const plan = await planChatConfirmation({ downloadPlan: check.sourcePlan, machineBytes: physicalMemoryBytes ?? 0,
        target: filePath ? { model: program.id, repo: confirmed?.repo ?? program.repo, file: filePath } : null });
      if (!["ready_to_download", "ready_across_computers"].includes(plan.status) || !plan.selection) return { kind: "failed", program, error: plan.reason, reasonCodes: check.reasonCodes ?? [] };
      clusterApproved = plan.status === "ready_across_computers" && !!confirmed;
      if (plan.status === "ready_across_computers" && !clusterApproved) return { kind: "failed", program, error: "shared_setup_confirmation_required" };
      if (confirmed && (plan.selection.sha256 !== confirmed.sha256 || plan.selection.sizeBytes !== confirmed.sizeBytes)) {
        return { kind: "failed", program, error: "confirmed_file_changed" };
      }
      filePath = String(plan.selection.path);
    }
    const f = filePath ? check.files.find(file => file.path === filePath) : check.defaultFile;
    catalogStore.rememberProgram(program);
    catalogStore.applyPlan(program.id, { ...check, defaultFile: f ?? null });
    program = catalogStore.getSnapshot().rows[program.id];
    // A first-run fit rejection must not become a deferred download on relaunch.
    if (physicalMemoryBytes !== undefined && !clusterApproved && (!f || !firstRunFits({ fileSizeBytes: f.sizeBytes, fit: f.fit }, physicalMemoryBytes))) {
      writePending(null);
      return { kind: "withheld", program };
    }
    if ((!confirmed && !isStarterChat(program)) || !check.downloadReady || !f?.downloadUrl || !/\.gguf$/i.test(f.path) || !/^[a-f0-9]{64}$/i.test(f.sha256 ?? '') || (!clusterApproved && fitOf(f).class !== "fits")) {
      // Exact links must not silently become a default-file download on relaunch.
      if (!filePath && isStarterChat(program)) writePending({ program, choice, at: Date.now(), physicalMemoryBytes });
      return { kind: "withheld", program };
    }
    // A repeated handoff rechecks the exact saved bytes instead of downloading again.
    const saved = (await api.downloads.list()).find(job => job.programId === program.id
      && job.fileName === f.path.split('/').pop() && job.url === f.downloadUrl
      && !['mismatch', 'partialVanished'].includes(job.state)
      && job.expectedSha256?.toLowerCase() === f.sha256?.toLowerCase());
    if (saved) {
      let job: Job | null = saved;
      if (["ready", "checkFailed"].includes(saved.state)) job = await api.downloads.recheck(saved.id);
      else if (explicitlySelected && ["paused", "cancelled", "offline", "failed", "diskFull"].includes(saved.state)) {
        const remaining = f.sizeBytes ? Math.max(0, f.sizeBytes - Math.max(0, saved.bytesDone || 0)) : null;
        const room = remaining !== null ? await api.diskPreflight(remaining) : null;
        if (room && !room.ok) return { kind: "noRoom", program };
        job = await api.downloads.resume(saved.id);
      }
      if (!job) return { kind: "failed", program, error: "saved_download_unavailable" };
      writePending(null);
      return { kind: "started", program, job };
    }
    const room = f.sizeBytes ? await api.diskPreflight(f.sizeBytes) : null;
    if (room && !room.ok) return { kind: "noRoom", program };
    const job = await api.downloads.start({
      programId: program.id,
      name: program.name,
      fileName: f.path.split("/").pop() || f.path,
      url: f.downloadUrl,
      expectedSha256: f.sha256,
      expectedSize: f.sizeBytes || null,
      newVersion: false,
      ...labelsForStart({ ...program, licenseLabel: check.licenseLabel ?? program.licenseLabel }, f.scanFlagged),
    });
    writePending(null);
    return { kind: "started", program, job };
  } catch (e) {
    return { kind: "failed", program, error: String(e) };
  }
}

export async function prepForChoice(choice: PrepChoice, programs: Program[]): Promise<PrepOutcome> {
  const program = pickCandidate(programs, choice);
  if (!program) return { kind: "none" };
  return prepProgram(program, choice);
}

let resumedThisLaunch = false;

/**
 * Once per launch: if a withheld pick is pending, run its ONE serve check and
 * start the download only if the files are now checked.
 */
export async function resumePendingPrep(): Promise<void> {
  if (resumedThisLaunch || !api.isApp) return;
  resumedThisLaunch = true;
  const pending = readPending();
  if (!pending?.program?.id) return;
  const out = await prepProgram(pending.program, pending.choice, pending.physicalMemoryBytes);
  if (out.kind === "started") writePending(null);
}

export function pctOf(job: Job | null): number | null {
  if (!job || !job.bytesTotal) return null;
  return Math.max(0, Math.min(100, Math.floor((job.bytesDone / job.bytesTotal) * 100)));
}
