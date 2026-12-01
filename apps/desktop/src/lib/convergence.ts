/**
 * Desktop v1 Convergence — build constants (DESKTOP_V1_CONVERGENCE_DOC §6).
 *
 * Every constant here gates a locked surface on a mechanism the build either
 * has or does not have. Flip one ONLY when the mechanism named beside it is
 * real in the binary — the copy it arms makes a claim about that mechanism.
 */
import { buildGate, journalGateTag, resolveJournalVerified } from "./journal-gate";
// The release gates live in ONE file the Rust core reads too (updates.rs
// `release_flags()`), so the renderer and the binary can never disagree.
import RELEASE_FLAGS from "../../src-tauri/src/release-flags.json";

/**
 * P1-15 — the egress-journal auto-fallback acceptance test (a scripted session
 * capturing ALL OS-level egress; every captured byte accounted for in the
 * rendered journal). The test exists (`npm run test:egress`,
 * `bin/egress-acceptance.mjs`); its verdict is bound to this exact source tree.
 *
 * `JOURNAL_VERIFIED_DECLARED` is the OWNER's flip. `JOURNAL_VERIFIED` — what the
 * screens read — is that declaration AND the build-time verdict
 * (`journal-gate.ts`): declared true + a passing verdict recorded on this tree
 * → gate OPEN (G2-1 → `See the full list` → W3-J1/J2, the W3-J4 first-run
 * card). Anything else → gate CLOSED on its own: Settings › What this app
 * sends renders W3-J3 (no `That’s the whole list.`, no "complete" header) and
 * the first-run card is the slim GC-1 card. Today the owner has not flipped it.
 */
export const JOURNAL_VERIFIED_DECLARED = false;
export const JOURNAL_VERIFIED = resolveJournalVerified(JOURNAL_VERIFIED_DECLARED, buildGate());
/** The build's verdict as a string; the privacy page carries it as `data-journal-gate`. */
export const JOURNAL_GATE_TAG = `${journalGateTag()};declared=${JOURNAL_VERIFIED_DECLARED};effective=${JOURNAL_VERIFIED}`;

/**
 * FC-W5-2 — Branch B: sign-in is HELD in v1. N-W5-15 renders as the account
 * state; the sign-in frames, W1-SYNC-1 and the I2-G2-1A six-things package
 * stay unwired.
 */
export const SIGN_IN_SHIPS = false;

/**
 * W1-ABOUT-3 — `[Read the license]` renders only if a LICENSE file ships in the
 * app bundle. The repo has no LICENSE and tauri.conf.json bundles none → off.
 */
export const LICENSE_IN_BUNDLE = false;

/**
 * P0-2 / G3-U1d — `What’s new in this version ›` stays hidden until a release
 * feed ships (no dead door, even when a feed carries a headline field).
 * Flip: `src-tauri/src/release-flags.json` `releaseFeedLive` (RELEASE.md).
 */
export const RELEASE_FEED_LIVE: boolean = RELEASE_FLAGS.releaseFeedLive;

/**
 * Signed Tauri updater capability. The native command also requires an
 * authenticated feed with installable:true and a valid archive signature.
 * Candidate feeds stay closed until the published build is qualified.
 */
export const SIGNED_UPDATER: boolean = RELEASE_FLAGS.signedUpdater;

/**
 * Run Anything capability planner on the detail confirmation path. Off until the
 * acceptance lane signs the native-backed confirmation UI.
 * Flip: `src-tauri/src/release-flags.json` `runAnythingCapability`.
 */
export const RUN_ANYTHING_CAPABILITY: boolean = RELEASE_FLAGS.runAnythingCapability
  || (typeof __HB_REVIEW_HOOKS__ !== "undefined" && __HB_REVIEW_HOOKS__ && import.meta.env.VITE_HB_RUN_ANYTHING_REVIEW === "1");
/**
 * Big models on small machines (MoE expert streaming): the "Will it run on
 * this machine?" panel, the Streams tier and Settings › Big models. Off until
 * the live Mac/Linux/Windows runs and the founder's UI review. The native
 * planner reads the same flag, so with it off every model loads as before.
 * Flip: `src-tauri/src/release-flags.json` `expertStreaming`.
 */
export const EXPERT_STREAMING: boolean = RUN_ANYTHING_CAPABILITY && (RELEASE_FLAGS.expertStreaming === true
  || (typeof __HB_REVIEW_HOOKS__ !== "undefined" && __HB_REVIEW_HOOKS__ && import.meta.env.VITE_HB_EXPERT_STREAMING_REVIEW === "1"));
/** One native P0 rollout gate; the server's catalog preview flag is separate. */
export const RUN_ANYTHING_CATALOG: boolean = RUN_ANYTHING_CAPABILITY;

/**
 * I2-G4B (R-6) — slow detail: the lighter rescue becomes the PRIMARY action.
 * Built, but it changes the detail page's primary button, so it ships OFF
 * until the founder has looked at it.
 */
export const I2_G4B_RESCUE_PRIMARY = false;

/**
 * P1-14 — the `huggingbay.xyz/run/{program}` deep-link chain (app claims the
 * URL, web routes it, phone enforces the 24h TTL). Not wired in this build →
 * the C-C3 handoff receipt (F-2 variants) and W2-SB share-back stay dormant
 * (reachable on the review index only).
 */
export const DEEP_LINK_WIRED = false;

/**
 * BHD-DESK-N-SWAP — the notify door's card: BHD-DESK-N2 (email capture) renders
 * ONLY when the founder's notify-resume call has landed AND the real two-email
 * backend (C18 contract: confirm + ready, then delete) is live for the desktop.
 * Neither is true → BHD-DESK-N1, the parked-honest card (collects nothing).
 * Flipping this also adds a network kind — G2-1 (`four things`) must be re-locked.
 */
export const NOTIFY_WIRED = false;

/** BHD-DESK-LW-1 — team-set threshold: a withheld row first seen more than this many days ago. */
export const LONG_WAIT_DAYS = 14;
