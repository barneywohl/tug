/**
 * Why a download did not start, in plain words. The server's download gates
 * (serve `reasonCodes`) and the desktop run planner (`desktop-run-plan.mjs`
 * reasons) are not connection problems and must never be reported as one.
 *
 *   temporary  the server could not check the file right now: retry later
 *   notReady   the file is not ready to download from Hugging Bay: pick another
 *   unsupported the app cannot chat with this file: pick another
 *   tooBig     it does not fit this computer: pick a smaller one
 *   network    a real transport failure (net.rs text)
 *   unknown    anything else: retry is offered, no cause is claimed
 */
import { describeNetFailure } from "./net-errors";

export type PrepFailureKind = "temporary" | "notReady" | "unsupported" | "tooBig" | "network" | "unknown";
export type PrepFailure = { kind: PrepFailureKind; what: string; next: string; retry: boolean };

/** Server serve-gate codes that mean the bytes are not publishable yet. */
const NOT_READY_CODES = new Set([
  "incomplete-manifest", "unverified-bytes", "manifest-not-final", "no-strictly-downloadable-files",
  "no-tested-run-plan", "bytes-not-on-storage", "not-mirrored",
]);
/** Server/plan states that mean the check itself was unavailable. */
const TEMPORARY = new Set([
  "DOWNLOAD_CHECK_UNAVAILABLE", "download-check-unavailable", "plan-readiness-unknown", "file-readiness-unknown",
  "saved_download_unavailable",
]);
const NOT_READY = new Set(["plan-not-downloadable", "file-not-downloadable", "no-files", "file-identity-incomplete"]);
const UNSUPPORTED = new Set([
  "execution-blocked", "task-not-chat", "architecture-unsupported", "context-unsupported",
  "single-gguf-weight-required", "chat-template-unproven", "chat_evidence_missing", "runtime-capabilities-unknown",
]);

const looksLikeNetwork = (text: string) => /unreachable|timeout|status \d{3}|failed to fetch|network/i.test(text);

export function describePrepFailure(error: string | null | undefined, reasonCodes: readonly string[] = []): PrepFailure {
  const code = String(error ?? "").trim();
  const codes = reasonCodes.map(String);
  if (code === "does-not-fit") {
    return { kind: "tooBig", what: "This model is too big for this computer.", next: "Choose a smaller model.", retry: false };
  }
  if (code === "confirmed_file_changed") {
    return { kind: "notReady", what: "This file changed. Check it again before downloading.", next: "Open the model again to see the current file.", retry: false };
  }
  if (TEMPORARY.has(code) || codes.some((c) => TEMPORARY.has(c))) {
    return { kind: "temporary", what: "Hugging Bay couldn’t check this file right now.", next: "Try again in a minute, or choose another model.", retry: true };
  }
  if (NOT_READY.has(code) || codes.some((c) => NOT_READY_CODES.has(c))) {
    return { kind: "notReady", what: "This file isn’t ready to download from Hugging Bay yet.", next: "Try another model.", retry: false };
  }
  if (UNSUPPORTED.has(code)) {
    return { kind: "unsupported", what: "The app can’t chat with this file yet.", next: "Try another model.", retry: false };
  }
  if (looksLikeNetwork(code)) {
    const net = describeNetFailure(code);
    if (net.kind === "busy" || net.kind === "server") return { kind: "temporary", what: net.what, next: net.next, retry: true };
    return { kind: "network", what: net.what, next: net.next, retry: true };
  }
  return { kind: "unknown", what: "Couldn’t start the download.", next: "Try again, or choose another model.", retry: true };
}

/** Permanent for this model right now: the next candidate should be tried instead. */
export function shouldTryAnotherModel(failure: PrepFailure): boolean {
  return failure.kind === "notReady" || failure.kind === "unsupported" || failure.kind === "tooBig";
}

/**
 * A download-plan answer that came from a failed server read rather than a
 * decision. Mirrors `isErrorDerivedDownloadPlan` in
 * apps/web/lib/download-plan-cache.mjs (the server never caches these): such a
 * document can carry `downloadReady:false` with not-ready gate codes for a
 * ready model, so it must read as "try again", never as "not ready".
 */
const ERROR_DERIVED_REASONS = new Set([
  "canonical-state-temporarily-unavailable", "canonical-state-budget-exhausted",
  "canonical-snapshot-unavailable", "search-primary-unavailable",
]);
export function planAnswerDegraded(plan: unknown): boolean {
  if (!plan || typeof plan !== "object") return true;
  const doc = plan as Record<string, any>;
  if (["degraded", "partial", "stale", "unknown", "unconfirmed"].includes(doc.status)
    || [doc.degraded, doc.partial, doc.stale, doc.unconfirmed].includes(true) || doc.readiness === "unknown") return true;
  const serve = doc.serve;
  if (!serve || typeof serve !== "object") return true;
  if (doc.serve_verdict?.freshness === "stale" || serve.serve_verdict?.freshness === "stale") return true;
  if (["degraded", "partial", "stale", "unknown", "unconfirmed"].includes(serve.status) || serve.readiness === "unknown"
    || [serve.degraded, serve.partial, serve.stale, serve.unconfirmed].includes(true)) return true;
  if (typeof serve.downloadReady !== "boolean" && !["ready", "blocked"].includes(serve.readiness)) return true;
  if (Array.isArray(doc.files) && doc.files.some((file: any) => ["degraded", "partial", "stale", "unknown", "unconfirmed"].includes(file?.status)
    || [file?.degraded, file?.partial, file?.stale, file?.unconfirmed].includes(true)
    || file?.serve_verdict?.freshness === "stale" || file?.readiness === "unknown")) return true;
  const state = doc.canonicalState;
  if (!state || typeof state !== "object") return false;
  return ERROR_DERIVED_REASONS.has(String(state.reason ?? "")) || ERROR_DERIVED_REASONS.has(String(state.executionAuthorityReason ?? ""))
    || state.scope === "canonical-postgres-snapshot-unavailable";
}

/** Why the "Open this model" check (website link → app) did not finish. */
export type HandoffFailure = { message: string; transient: boolean; modelPage: boolean };

export const HANDOFF_TEMPORARY = "Hugging Bay couldn’t check this model right now. Try again in a minute.";
export const HANDOFF_IDENTITY = "This link no longer matches the model on Hugging Bay. Review the model page.";
export const HANDOFF_UNKNOWN = "This model could not be checked. Try again.";

export function describeHandoffFailure(reason: unknown): HandoffFailure {
  // Native commands reject with their error text; JS steps throw Errors.
  const code = (reason instanceof Error ? reason.message : typeof reason === "string" ? reason : "").trim();
  if (code === "pinned_sha_mismatch") return { message: "The link’s file hash does not match. Review the model page.", transient: false, modelPage: true };
  if (code === "pinned_size_mismatch") return { message: "The link’s file size does not match. Review the model page.", transient: false, modelPage: true };
  if (code === "identity_changed") return { message: HANDOFF_IDENTITY, transient: false, modelPage: true };
  // A degraded/partial answer, or a 200 without a serve decision (catalog.rs "no serve block").
  if (code === "plan_temporarily_unavailable" || code === "no serve block") return { message: HANDOFF_TEMPORARY, transient: true, modelPage: false };
  if (looksLikeNetwork(code)) {
    const failure = describePrepFailure(code);
    const timeout = describeNetFailure(code).kind === "timeout";
    return { message: `${failure.what} ${failure.next}`, transient: failure.kind === "temporary" || timeout, modelPage: false };
  }
  return { message: HANDOFF_UNKNOWN, transient: false, modelPage: false };
}
