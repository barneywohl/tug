/**
 * P1-15 — the egress-journal auto-fallback.
 *
 * `JOURNAL_VERIFIED` (convergence.ts) is NOT a plain flag. It is the owner's
 * declaration (`JOURNAL_VERIFIED_DECLARED`) AND-ed with the build-time verdict
 * of the egress acceptance test (`bin/egress-acceptance.mjs` →
 * `egress-acceptance/verdict.json`, read by `bin/journal-verdict.mjs` and
 * injected by Vite as `__HB_EGRESS_GATE__`).
 *
 * The verdict is bound to a fingerprint of the whole app source (renderer +
 * Rust core + Cargo.lock + tauri.conf.json). So the gate-OPEN copy (G2-1 →
 * `See the full list` → W3-J1/J2, the W3-J4 first-run card) can only render
 * when the exact tree being built is the tree the test passed on. Any
 * unaccounted byte in the test, a missing verdict, or ANY source change since
 * the verdict → this resolves false and the build falls back to the
 * gate-CLOSED copy (W3-J3 + the slim GC-1 card) on its own.
 */

export type EgressGate = {
  /** A verdict file exists. */
  present: boolean;
  /** The verdict says every captured byte was accounted for. */
  pass: boolean;
  /** The verdict was recorded on exactly this source tree. */
  fingerprintMatches: boolean;
  /** Plain-words reason when the gate is not open. */
  reason: string;
};

declare const __HB_EGRESS_GATE__: EgressGate | undefined;
declare const __HB_EGRESS_GATE_TAG__: string | undefined;

/**
 * The build's gate as one string (`hb-journal-gate:open` or
 * `hb-journal-gate:closed:<reason>`). The privacy page renders it as
 * `data-journal-gate`, so the built bundle and the live screen both carry the
 * verdict the build was made with — `bin/journal-fallback-proof.mjs` reads it.
 */
export function journalGateTag(): string {
  if (typeof __HB_EGRESS_GATE_TAG__ === "undefined" || !__HB_EGRESS_GATE_TAG__) return "hb-journal-gate:closed:no verdict was injected at build time";
  return __HB_EGRESS_GATE_TAG__;
}

/** The build-time gate, or the honest "no verdict" gate when nothing was injected. */
export function buildGate(): EgressGate {
  if (typeof __HB_EGRESS_GATE__ === "undefined" || !__HB_EGRESS_GATE__) {
    return { present: false, pass: false, fingerprintMatches: false, reason: "no egress verdict was injected at build time" };
  }
  return __HB_EGRESS_GATE__;
}

/** The one rule: declared AND passed AND recorded on this exact tree. */
export function resolveJournalVerified(declared: boolean, gate: EgressGate): boolean {
  return declared && gate.present && gate.pass && gate.fingerprintMatches;
}
