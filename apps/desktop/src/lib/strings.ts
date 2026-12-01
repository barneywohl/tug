/**
 * W1 copy locks — byte-exact from APP_LOCKS.md §1.
 *
 * VERBATIM LAW (handoff §2.2): every string here is copied character-for-character
 * from APP_LOCKS.md. Changing any [LOCK]/[EXACT] string triggers a new Jev pass.
 * Typography is deliberate: ' = U+2019, — = U+2014, → = U+2192, ✓ = U+2713,
 * … = U+2026, ▸ = U+25B8, ● = U+25CF, ✕ = U+2715. Never substitute ASCII lookalikes.
 *
 * The strings are stored in their canonical Mac wording. The {machine} slot
 * (handoff §5.6) is applied mechanically at render by `applyMachineSlot` for
 * Windows ("this Mac" -> "this PC"); the Mac wordings themselves are never
 * re-litigated.
 */

export const W1 = {
  PLATFORM_STATEMENT: "Mac (Apple silicon) available. Linux: the hbay command-line tool. Windows coming soon.",
  CLI_INSTALL_COMMAND: 'curl -fsSL "https://huggingbay.xyz/cli/install.sh" | sh',
  // 1.1 Welcome — F1-S1
  W1_1: "Welcome to The Hugging Bay.",
  W1_2: "AI models that run on your own computer.",
  W1_3: "First, we’ll read this Mac’s memory to estimate which models may fit. The check happens on this machine.",
  W1_4: "Check this Mac",
  W1_5: "No admin password needed. It installs just for you.",

  // 1.2 Checking — F1-S2
  W2_1: "Checking this Mac…",
  W2_2: "to estimate which models may fit.",
  W2_3: "Reading memory…",
  W2_4: "Reading the chip…",
  W2_5: "Estimating memory needs…",
  CHECK: "✓",
  W2_6: "This takes a few seconds.",
  // BHD-DESK-CHK-1 — quiet line under W2_6 (the probe is local: tauri.ts machine probe, no network)
  W2_CHK: "This check happens on this Mac. Nothing is sent.",
  W2_7_PREFIX: "Taking too long? ",
  W2_7_ACTION: "Skip the check",
  W2_8: "You’re offline. That’s fine. The check runs on this Mac, and this app works offline. You’ll need the internet to download a model.",

  // 1.3 Result — F1-S3
  W3_1: (gb: number) => `This Mac has ${gb} GB of memory.`,
  W3_2: "We’ll suggest small chat candidates using a memory estimate. Each file still needs its own chat support check.",
  W3_3: "Memory is the space your computer uses to think while it works.",
  W3_4: "What did you check? ▸",
  // BHD-DESK-W35-1 (SUPERSEDES W3-5): the scope is its own sentence
  W3_5: "We read this Mac’s memory size and chip type, on this machine. During this check, nothing was sent anywhere.",
  W3_6: "See chat candidates",
  W3_7: "Smaller models generally need less memory. We’ll suggest a small chat candidate first.",
  W3_8: "This Mac needs one extra piece to run models well.",

  // 1.4 One question — F1-S3b
  WQ_1: "What do you want to try first?",
  WQ_2_T: "Chat with an AI",
  WQ_2_D: "ask questions, get explanations",
  WQ_3_T: "Get writing help",
  WQ_3_D: "drafts, rewrites, ideas",
  WQ_4_T: "Just looking around",
  WQ_4_D: "no download, just browse",
  WQW_5: "We’ll suggest a smaller chat candidate. Answer quality varies by model.",
  // WQ-5b (convergence, SUPERSEDES WQ-5): the universal quiet line under the cards —
  // true because a tap on a withheld program registers a real deferred prep
  // (w1/prep.ts) that starts once its files are checked.
  // BHD-DESK-WQ5-1 (SUPERSEDES WQ-5) — under the two download cards ONLY, and ONLY when the pick is
  // known download-ready from the cached (fresh) list; otherwise WQ-5b renders in the same slot.
  WQ5_1: "Tapping one starts its download in the background. It keeps going while you look around.",
  WQ_5B: "Tapping one gets it ready in the background when its files are checked. Keep looking around.",
  // W1-ONEQ-WITHHELD — tapped card whose program is withheld (no bar, no percentage)
  ONEQ_WITHHELD: (_program: string) => "Can’t download this one yet.",
  ONEQ_NOTIFY: "Tell me when it’s checked →",
  // W1-ONEQ-PREP — ONLY for a download-ready program; {pct} = the real download's measured percentage
  ONEQ_PREP: (program: string, pct: number) => `Getting it ready. ${program} · ${pct}%`,

  // DA-1…DA-4 — the 3-question estimate (probe-fail W2A-3 path + F2-S7 machine-unknown path)
  DA_Q: (n: number) => `Question ${n} of 3`,
  DA1_H: "How old is this computer?",
  DA1_A: "Less than 2 years",
  DA1_B: "2 to 5 years",
  DA1_C: "More than 5 years",
  DA_NOTSURE: "Not sure. Help me choose",
  DA1_PRIVACY: "Your answers stay on this Mac.",
  DA2_H: "When lots of things are open at once, this computer…",
  DA2_A: "Stays quick",
  DA2_B: "Slows down a little",
  DA2_C: "Really struggles",
  DA3_NOTE: "Choose what you want to try. Next, we’ll show you a model from the catalog.",
  DA4_H: "A model to look at.",
  DA4_STRONG: "Your answers suggest starting with a small chat candidate.",
  DA4_WEAK: "We’ll suggest a smaller chat candidate first.",
  DA4_HEDGE: "This is an estimate, not a measurement. Each download still gets its own check.",
  DA4_SEE: "See chat candidates",
  DA4_OVER: "Start over",

  // 1.5 Probe-fail — F1-S2 all-fail
  W2A_1: "The check couldn’t read this Mac.",
  W2A_2: "Answer 3 quick questions instead. We’ll estimate a starting point from your answers.",
  W2A_3: "Answer 3 questions",
  W2A_4: "Skip for now",

  // 1.6 Reinstall — F1-S5
  // W5-1 (N≥2) + DA-5 slot grammar for N=0 / N=1 (kills "Your 0/1 downloaded programs")
  W5_1: (n: number) =>
    n === 0
      ? "Welcome back. Your library is as you left it. Nothing to re-download, nothing to set up again."
      : n === 1
        ? "Welcome back. Your 1 downloaded model is still here. Nothing to re-download, nothing to set up again."
        : `Welcome back. Your ${n} downloaded models are still here. Nothing to re-download, nothing to set up again.`,
  W5_2: "Open my Library",
  W5_3: "Browse more models",
  // stale profile (frame w1_reinstall_stale): same body, no program rows, degraded quiet line + re-check door
  W5_STALE_QUIET: "We couldn’t re-check this machine just now. Fit labels are paused until we do.",
  W5_STALE_ACTION: "Check my computer",

  // 1.7 Skip toast — F1-S6
  W6_1: "Skipped the check. You can run it anytime from Settings.",

  // 1.8 Wrong-OS installer
  WR_1: "This installer is for Mac.",
  WR_2: "You’re on Windows. This file can’t run here. Nothing was installed or changed.",
  WR_3: "Browse the library",

  // 1.9 Linux door (no "yet", no promise; FC-15)
  WRC_1: "Hugging Bay on Linux",
  WRC_3: "Browse the library",

  // 1.10 Integrity failure
  WI_1: "Something’s missing.",
  WI_2: "This copy of Hugging Bay looks incomplete. Run the installer again. It resumes where it stopped.",
  WI_3: "Your downloads and library are untouched.",

  // 1.11 Aged-out OS — first-install only (built; update-path anchor is HELD FC-A13)
  AGE_1: "This Mac is too old for Hugging Bay.",
  AGE_2: "It needs a newer version of macOS, and this Mac can’t install it. There’s nothing to fix. But the library still works in your browser.",
  AGE_3: "Browse the library",
  AGE_4: "Learn more",

  // 1.12 Chromebook door
  CB_1: "Hugging Bay on Chromebook",
  CB_2: "A Chromebook can’t run Mac or Windows apps. And there’s nothing to fix here. But the library works fine on this Chromebook: browse every model, save the ones you like, and open your shortlist on a Mac to pick up right where you left off. Your shortlist becomes a link. No account, no email.",
  CB_3: "Browse the library",
  CB_4: "Get the app for Mac",

  // Inherited frames (referenced verbatim from their own rounds)
  // F2-S7 machine-unknown door
  MU_1: "We don’t know this machine yet.",
  MU_2: "Showing 47 models. Fit labels are paused until we check. Or you answer 3 quick questions.",
  MU_3: "Check my computer",
  MU_4: "Or answer 3 quick questions instead",
  // F11(h) nothing-fits
  NF_1: "✕ This machine can’t run this model. It needs about 8 GB of memory to run, and yours has 2 GB.",
  NF_2: "Nothing in the library fits 2 GB of memory yet. Not even the smallest model. But your shortlist can travel: save it here, open it on a Mac.",
  NF_3: "Save my shortlist for another computer",
  NF_4: "Browse the library anyway",
  // F11(g) OOM recovery
  OOM_1: "Harbor Chat 8B was too big for this Mac’s memory. It couldn’t load.",
  OOM_2: "Your Mac is fine; nothing broke, and nothing else was affected.",
  OOM_3: "Use the lighter Harbor Chat 3B instead",
  OOM_4: "Try the full version again",
  OOM_5: "Closing other apps won’t free enough. The model needs about 8 GB and this Mac has 4 GB.",
  // F11(f) quant fallback
  QF_1: "✕ The full Harbor Chat 8B can’t run on this Mac. It needs about 8 GB of memory to run, and this Mac has 4 GB.",
  QF_2: "So we picked the lighter Harbor Chat 3B. It needs about 3 GB, and this Mac has 4 GB. It answers everyday questions just as well. Writing help, explanations, ideas.",
  QF_3: "Download the lighter version (1.8 GB)",
  QF_4: "I want the full version anyway. It’ll likely run out of memory",
} as const;

/**
 * The {machine} slot (handoff §5.6): mechanical Mac -> PC substitution for
 * Windows, or device for Linux. The locked templates themselves stay unchanged.
 * Order matters — longer/possessive forms first.
 */
export function applyMachineSlot(text: string, osFamily: string): string {
  if (osFamily !== "linux" && osFamily !== "windows") return text;
  return text.replace(/\bMac\b/g, "computer");
}
