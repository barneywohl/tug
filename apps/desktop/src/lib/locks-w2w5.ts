/**
 * W2 + W5 copy locks — byte-exact from APP_LOCKS.md §2, §5, §7, §8, §9 and the
 * per-group FLOW_PROPOSAL build specs / frames.
 *
 * VERBATIM LAW (handoff §2.2): every string is copied character-for-character.
 * Typography: ’ U+2019 · — U+2014 · → U+2192 · ✓ U+2713 · … U+2026 · ▸ U+25B8
 * · ● U+25CF · ✕ U+2715 · “ ” U+201C/U+201D. Never ASCII lookalikes.
 *
 * Strings are stored in their canonical Mac wording; `applyMachineSlot`
 * (strings.ts) substitutes "this PC" on Windows mechanically.
 *
 * Marks: [DRAFT] = designed, not Jev-locked (kept as the package shipped it);
 * [BUILD-DRAFT] = new in this build because a locked line would be UNTRUE for
 * the mechanism as built — flagged in the lane report for a Jev pass.
 */

export const W2 = {
  READY_CHIP: (size: string | null) => size ? `Ready · ${size}` : "Ready",
  CHECKING_CHIP: "Checking…",
  UNAVAILABLE_CHIP: "Not available",
  DOWNLOAD_NAME: (name: string, size: string | null) => `Download ${name}${size ? `, ${size}` : ""}`,
  LIST_LOADED: (n: number) => n ? `Loaded ${n} ${n === 1 ? "model" : "models"}.` : "The model list is empty.",
  LIST_LOAD_FAILED: "Couldn’t refresh the model list. Try again.",
  READINESS_CHANGED: (n: number, label: string) => `${n} ${n === 1 ? "model" : "models"} changed to ${label}.`,
  DOWNLOAD_MODEL: "Download model",
  CHAT_BUTTON: "Chat",
  UPDATING_LIST: "Updating list…",
  LIST_SUMMARY: (ready: number, total: number, time: string) => `${ready} of ${total} ready on this Mac · list from ${time}`,
  LIST_SUMMARY_UNKNOWN: (ready: number, total: number, time: string) => `${ready} of ${total} ready · list from ${time}`,
  REFRESH_FAILED: (time: string) => `Couldn’t refresh. Showing the list from ${time}.`,
  TOO_BIG_CHIP: "Too big for this Mac",
  FIT_SENTENCE: (need: number, have: number, verdict: string) => `Estimated memory: about ${need} GB · this Mac has ${have} GB · ${verdict}`,
  FITS_VERDICT: "Estimated to fit",
  TOO_BIG_VERDICT: "Too big",
  // ---- F2 shelf (proposal §6.1)
  H1: "Discover",
  HERO: "AI models for your own computer. The chat answers on this Mac.", // [LOCKED Winner 2026-09-30 W2.HERO re-lock]
  SEARCH_PH: "Search models…",
  STRIP: (gb: number) => `Fit check: Checked against your Mac · ${gb} GB. Nothing was uploaded.`,
  FIT_EXPLANATION: "The memory estimate uses the file size and this Mac’s memory. It does not establish chat support.",
  STRIP_LINK: "How is fit checked?",
  CHIP_CHAT: "Chat models",
  CHIP_CODE: "For writing code",
  CHIP_PICTURES: "For making pictures",
  CHIP_FITS: "Estimated to fit",
  CHIP_SMALL: "Small downloads · under 2 GB",
  CHIP_EXPERT: "More filters",
  COUNT: (shown: number, total: number) => `Showing ${shown} of ${total} models`,
  COUNT_ALL: (n: number) => `Showing ${n} models.`,
  FILTER_ON: "1 filter on",
  CLEAR_ALL: "Clear all",
  // A-1 indicator row — string-identical F2/F3/F8 (W2-006 [EXACT])
  FIT_RUNS: (need: number, have: number) => `● Runs on this Mac. Needs about ${need} GB of memory. This Mac has ${have} GB.`,
  FIT_HOW: "How we check",
  FIT_SLOW: (need: number, have: number) => `● Might be slow on this Mac. Needs about ${need} GB of your ${have} GB.`,
  FIT_WHY: "Why?",
  FIT_NO: (need: number, have: number) => `✕ This Mac can’t run this one. It needs about ${need} GB of memory to run, and this Mac has ${have} GB.`,
  FIT_UNKNOWN: "We can’t check the fit. We don’t know your machine.",
  FIT_UNKNOWN_ACTION: "Check my machine (3 questions)",
  SIZE_UNKNOWN: "We can’t show this file’s size. It’s unknown, but everything else works.", // W4 [KEPT]
  PURPOSE_CHAT: "Chat with it. Ask questions, get explanations, draft anything.",
  ABOUT_DL: "About this download",
  READY_DL: (size: string) => `Ready to download; ${size}.`,
  DL_BTN: (size: string) => `Download (${size})`,
  // A5-COUNT-SPLIT: every count slot ships a 1-form and an N-form (A5-HID-1 / A5-HID-N).
  HIDDEN: (n: number) =>
    n === 1
      ? "We hid 1 model that needs a bigger computer. So you don’t download something that can’t run."
      : `We hid ${n} models that need a bigger computer. So you don’t download something that can’t run.`,
  SHOW_ANYWAY: "Show anyway",
  HIDE_AGAIN: "Hide them again",
  SHOWANYWAY_HEAD: "Showing the hidden ones too. These won’t run on this Mac.",
  SEE_FIT: "See models that fit this Mac",
  SLOW_HEAD: (n: number) => `Not sure about these ${n}. They might run slowly on your computer:`,
  // shelf states
  LOADING: "Getting the newest model list…",
  PARTIAL: "The newest list wouldn’t load. Here’s what we have saved.",
  // Licence + scan LABELS (website display policy, founder 2026-09-29/30): information
  // only, never a block. The licence line itself is built in Rust (labels.rs) as
  // "License: {license}" / LICENSE_UNKNOWN / LICENSE_NONE.
  LICENSE_UNKNOWN: "License: unknown", // [LOCKED LL1]
  LICENSE_NONE: "License: unknown", // [LOCKED founder copy]
  SCAN_FLAGGED: "Security scan flagged this file", // [LOCKED founder copy]
  SCAN_MECHANISM: "An automated file-pattern scan matched something in this file.", // [LOCKED SF-1]
  // Renders only when nothing is saved (first load failed); PARTIAL's "here’s what we have saved" would be false.
  PARTIAL_NONE: "The newest list wouldn’t load.", // [LOCKED Winner 2026-09-30 (35)]
  TRY_AGAIN: "Try again",
  CHECK_WRONG: "Check what’s wrong",
  STALE: (date: string) => `Model list saved ${date}.`, // W2-008 [DRAFT]
  EMPTY: "No models in the list right now.",
  EMPTY_ACTION: "Check for new models",
  EMPTY_CHIP: "no models",
  OFFLINE: "You’re offline. Showing your saved list. You’ll need the internet to download a model.", // W2-007 [DRAFT]
  // search
  // I2-G1A (kills “your words, our chip”) — quiet line under the results, ≥1 match
  MATCHED: (q: string) => `These matched “${q}”. Searched by what each model is for, not its name.`,
  // I2-G1B — zero results, no typo suggestion. `{n}` binds the real catalog count (the frame shows 47).
  NORESULTS: "No models do that one.",
  NORESULTS_TRY_PREFIX: "Try “write”, “chat” or “code”, or browse ",
  NORESULTS_ALL: (n: number) => `all ${n} models`,
  NORESULTS_TRY_SUFFIX: ".",
  DYM: (s: string) => `Did you mean “${s}”?`, // C-B1
  // machine unknown (F2-S7)
  MU_CHECK: "Check my computer",
  MU_WIZARD: "Or answer 3 quick questions instead",
  // expert filters (F2-S4)
  EXPERT_HEAD: "More filters",
  EXPERT_SUB: "The defaults already choose well.",
  EXPERT_SIZE: "Size",
  EXPERT_SIZE_NOTE: "smaller files download faster and need less memory",
  EXPERT_LICENSE: "License",
  EXPERT_LICENSE_NOTE: "who’s allowed to use it and how", // C-C12
  EXPERT_FORMAT: "Format",
  EXPERT_FORMAT_NOTE: "the file type. The default is fine",
  EXPERT_SHOW: (n: number) => `Show ${n} models`,
  // "Your match" card (W2-004 [EXACT]) — obtainability line renders ONLY when hosted (T2 binding)
  MATCH_H: "Your match",
  MATCH_FOR: (gb: number) => `Chat candidates for a Mac with ${gb} GB of memory.`,
  MATCH_FIT: (need: number) => `● Estimated to fit. Needs about ${need} GB of memory.`,
  MATCH_OBTAIN: "Download it here from Hugging Bay.",
  MATCH_BTN: "Download →",
  MATCH_RUNKIT: "See a run kit",
  MATCH_CHANGE: "Change answers",

  // ---- F3 detail (proposal §6.8)
  NOT_FACT: "Not a fact-checker. Not a search engine. It can be confidently wrong.",
  TRY_LABEL: "Try asking:",
  TRY_1: "Explain photosynthesis like I’m five",
  TRY_2: "Help me write a thank-you note",
  TRY_LINE: "Not sure what you’d use it for? Try one question. That’s the whole test.",
  RUNKIT: "On this screen you get the run kit: the files to download, a plain explanation of the model, and the checks that prove the files arrived unchanged.", // W2-005 [EXACT], suppressed when fingerprint-less
  ABOUT_DL_LINK: "About this download ›",
  L4: "You don’t need to know what a “model” is. This is the one for chatting.",
  PROMISE: "We’ll check the file when it arrives. Every file has a fingerprint. We’ll compare yours to the one we published.",
  FINGERPRINT_LINK: "File fingerprint (for experts) ›",
  VERIFY_AGAIN: "Verify again",
  APPEARS: "It’ll appear in your Library when it’s done. There’s nothing to find or clean up.",
  SLOW_LINE: (rescue: string) => `This file may answer slowly. Consider the smaller ${rescue}.`, // W2-010 [DRAFT]
  // I2-G4A — no-fit: the rescue becomes the primary action (kills the “Not downloading…” narration)
  NOFIT_RESCUE: (rescue: string, size: string) => `The lighter ${rescue} fits this Mac; ${size}.`,
  // I2-G4B — slow: rescue-primary inversion (behind I2_G4B_RESCUE_PRIMARY, default OFF — R-6)
  SLOW_RESCUE: (rescue: string, size: string) => `The lighter ${rescue} is faster on this Mac; ${size}.`,
  SLOW_GET_LIGHTER: (size: string) => `Get the lighter one (${size})`,
  SLOW_ANYWAY: (size0: string) => `Download the ${size0} one anyway`,
  // Winner-approved scope: the ✓ names the machine that ran the SHA-256 match, so
  // it cannot be read as a Hugging Bay verification while the web says withheld.
  CHECKED: "✓ Checked on this Mac. This is the file we expected.",
  CHECKED_LIMIT: "That proves the file arrived unchanged, not that it is safe or supports chat.",
  START_CHATTING: "Start chatting",
  UPDATE_HEAD: (size: string) => `A newer version is ready; ${size}.`,
  UPDATE_SUB: "We’ll check the new file the same way. The old one keeps working until the new one passes.",
  UPDATE_BTN: (size: string) => `Update (${size})`,
  DISKSHORT: (size: string, free: string) => `Not enough room to download. The download needs ${size}, and this Mac has ${free} of free storage. Memory and chat support are separate checks.`,
  DISKSHORT_ACTION: "See how to free up space",
  UNKNOWN_FIT: "Fit check unavailable. We don’t know this machine. You can still download if you’re sure it fits.",
  FILEPICK: "Other files (for experts) ›",
  FILEPICK_DEFAULT: "This is the one for chatting.",
  // NV-5 serve check (W2-003 / C-A4 / W2-002 — all [EXACT]/[LOCK])
  SERVE_PENDING: "Making sure the download will work. One moment.",
  SERVE_PHASE: (p: string) => `${p}… ✓`,
  SERVE_NOTHING: "Nothing will start until the check answers.",
  SERVE_FAILED: "We couldn’t reach this download. The file isn’t available right now.",
  SERVE_FAILED_INTACT: "Nothing was downloaded, nothing changed.",
  // C-A10 preflight armed
  PREFLIGHT_OK: (name: string, size: string, free: string) => `${name} needs ${size}. This Mac has ${free} of free storage. Plenty of room.`,
  PREFLIGHT_OK_ROOM: (name: string, size: string, free: string) => `${name} needs ${size}. This Mac has ${free} of free storage.`,
  PREFLIGHT_TICKS: "Estimated to fit in memory. This does not establish chat support.",
  PREFLIGHT_BTN: (size: string) => `Download ${size}`,
  PREFLIGHT_QUIET: "The download pauses safely if you go offline. It picks up where it stopped.",
  // F4-S1 V-0 (disk short, on the rail)
  S1: (name: string, size: string, free: string) => `${name} needs ${size}. This Mac has ${free} of free storage.`,
  S1_DL: "Download",
  S1_NOROOM: "Not enough room on this Mac.",
  S1_RESCUE: (name: string, size: string) => `Get ${name} instead; ${size}, fits this Mac`,

  // ---- F4 rail
  RAIL_GETTING: "Getting",
  RAIL_CHECKING: "Checking",
  RAIL_READY: "Ready",
  RAIL_VERSION: "This file is estimated to fit. Chat support is checked separately.",
  S0_HEAD: "This one’s already downloaded. Checked and ready.",
  S0_AGAIN: "Download it again anyway",
  S0NEW_HEAD: "There’s a newer version of this file. Downloading it fresh.",
  S0NEW_SUB: "The old check doesn’t carry over. The new file gets the full check.",
  CONNECTING: "Getting the download ready…", // C-A6
  CONNECTING_SUB: "Contacting the download server. This usually takes a few seconds.", // I2-3-CN-1
  CANCEL: "Cancel",
  CANCEL_DL: "Cancel download",
  PAUSE: "Pause",
  S2: (pct: number, done: string, total: string) => `Downloading; ${pct}% · ${done} of ${total}.`,
  S2_ETA: (eta: string) => `About ${eta} left.`,
  S2_ETA_WITHDRAWN: "Speed dipped. Hiding the time estimate until it’s steady again.", // C-A11
  S2_BG: "You can close the window. The download keeps going in the background.",
  HANDOFF_LINE: "Sent from your phone. Downloading now.", // C-C11
  S6: (done: string, total: string) => `Paused; ${done} of ${total} is saved.`,
  RESUME: "Resume download",
  S8_HEAD: "The download stopped. Your disk is full.",
  S8_SUB: (done: string, total: string) => `${done} of ${total} is saved. Free space and the download continues on its own.`,
  OPEN_LIBRARY: "Open Library",
  S10: (pct: number, done: string, total: string) => `Welcome back. Your download resumed at ${pct}%. ${done} of ${total} was already saved.`,
  S13_HEAD: (size: string) => `You’re on mobile data. This download is ${size}.`,
  S13_WAIT: "Wait for wifi",
  S13_ANYWAY: "Download anyway",
  S14_HEAD: "The saved part of this download is gone. The temporary file was deleted.",
  S14_BTN: "Download again",
  S15: "Downloaded; checking the file…",
  S15_SUB: "This usually takes a few seconds.",
  S16_MEANS_Q: "What does this mean for me? ›",
  S16_MEANS_A: "It means the file arrived exactly as published. Nobody changed it on the way down. It says nothing about what the model does when you run it.",
  CHECK_AGAIN: "Check again",
  S17_HEAD: "This file isn’t the one we expected. Don’t use it.",
  S17_CAUSE: "The file’s fingerprint doesn’t match the one we published, so this copy can’t be trusted. Your other downloads and chats are fine.", // C-B7
  S17_BTN: "Delete it and download again",
  S18_HEAD: "We couldn’t run the check on this file.",
  S18_SUB: "That doesn’t mean the file is bad. It means we don’t know. Don’t treat it as checked.",
  S18_CHAT: "Chat",
  S18_OFF: "We don’t know this is the right file yet. Chatting stays off until the check passes.",
  S18_RETRY: "Try the check again",
  OFFLINE_MID: "You’re offline. The download is paused.", // W2-009 [DRAFT]
  OFFLINE_SAVED: (done: string, total: string) => `${done} of ${total} is saved.`,
  OFFLINE_CONT: "It’ll continue on its own when you’re back online.",
  STALLED_HEAD: "The download is stuck. It hasn’t moved for a while.", // C-A7
  STALLED_SUB: (done: string, total: string) => `${done} of ${total} is saved. Nothing is lost.`,
  WAIT_SEE: "Wait and see",
  CANCELLED_HEAD: (done: string, total: string) => `Download stopped; ${done} of ${total} is saved.`, // C-A8
  CANCELLED_SUB: "Nothing was deleted. The saved part stays here.",
  DELETE_PARTIAL: "Delete the partial file",
  FAILED_HEAD: "The download couldn’t finish.", // C-A9
  FAILED_SUB: (pct: number, done: string, total: string) => `The connection broke at ${pct}%; ${done} of ${total} is saved and safe.`,
  FAILED_SUB_NORESUME: (pct: number) => `The connection broke at ${pct}%.`, // honesty guard: no "saved and safe" without Range
  FAILED_SUB_NOBYTES: "The connection broke before anything was saved.", // [BUILD-DRAFT]
  DELETE: "Delete",
  STRIKE_HEAD: (pct: number) => `The download keeps stopping at ${pct}%.`, // C-A5a
  STRIKE_SAFE: (done: string, total: string) => `What’s saved is safe; ${done} of ${total}, nothing lost.`,
  STRIKE_ADVICE: "The connection isn’t holding. If you can, try a different network. Or wait a bit and try again.",
  HASHRESUME_HEAD: "The saved part didn’t check out, so this download is starting over.", // C-B5
  HASHRESUME_SUB: (cleared: string) => `${cleared} was saved, but it didn’t match. So we cleared it. Your other downloads and chats are fine.`,
  HASHRESUME_BTN: "Download again",
  HASHRESUME_DEL: "Delete the download",
  QUEUED: "Queued. Starts when the current download finishes.", // C-B8
  QUEUED_SUB: (a: string, b: string) => `${a} is downloading now; ${b} is next.`,
  INTERRUPTED: "The app closed during this download.",
  INTERRUPTED_SUB: "Picking up where it stopped…",
  // diagnosis lines (C-A5a/C-A7 "Check what's wrong") — [BUILD-DRAFT], plain measured facts
  DIAG_REACHABLE: "The download server answered just now.",
  DIAG_UNREACHABLE: "The download server didn’t answer just now. Check your connection.",
  DIAG_ROOM: (free: string, need: string) => `${free} free on this Mac; the rest of this download needs ${need}.`,
  DIAG_PARTIAL: "The saved part is on disk.",
  DIAG_NOPARTIAL: "Nothing has been saved yet.",
  // W4 ready card actions used on the rail (LOCK)
  OPEN_IN_LIBRARY: "Open in Library →",
  REVEAL: "Reveal in Finder",
  // downloads list surface
  DL_EMPTY: "Nothing downloading right now.",
  DL_BROWSE: "Browse models",

  // ---- C-C3 handoff receipt + F-2-HANDOFF-WITHHELD (R-2) + GAP-AE — dormant until P1-14
  CC3_HEAD: "Your phone sent this.",
  CC3_NAME_REST: ", the model from your phone.",
  CC3_HOW: "You opened the link from your phone. That’s how we knew.",
  CC3_FIT: (need: number, have: number) => `● Fits this Mac. Needs about ${need} GB of memory. This Mac has ${have} GB.`,
  CC3_NOT_THIS: "Not this one; show me everything",
  // W2-SB (SUPERSEDES C-C4) — share-back sheet, dormant until P1-14
  SB_HEAD: (name: string) => `Send ${name} to your phone.`,
  SB_BODY: "Copy the link, or share it however you like. It opens the model’s page on your phone, and it lasts a day.",
  SB_COPY: "Copy link",
  SB_SHARE: "Share…",
    // ---- GAP 1 · G1-D1 desktop Discover, run-first (BUILD_GAPS_LOCKS) — all [LOCK]
  G1_SUB: "Downloads appear here once a model’s files are checked.",
  G1_RUNNING: "Running on this Mac.",
  G1_WITHHELD: "Not downloadable yet. Files still being checked.",
  // W4-D1-RW clause — quiet second line (I2-2-D1-LINE), ONLY on rows whose bytes are on storage (W4-D1-5D)
  D1_CLAUSE: "The files are on our storage. What’s not finished is the check.",
  // STATE-B (W4-STATEB-SUB / W4-READY-ROW / I2-2) — dormant until the ready set is non-empty
  D4_1: (program: string) => `${program} is checked and ready.`,
  D4_2: (names: string) => `${names} are checked and ready.`,
  // [LOCKED Winner 2026-09-30 Part D] Discover intro, CAP rule: three names, then the count
  // of the rest ({n} = ready − 3, live, never asserted); "Plus {n} more." only when n ≥ 1.
  INTRO_CAP: (a: string, b: string, c: string, n: number) =>
    `Start with ${a}, ${b}, or ${c}.${n >= 1 ? ` Plus ${n} more.` : ""} These are chat candidates with a memory estimate.`,
  D4_3_ONE: (pack: string) => `${pack}: 1 of its files is checked and ready. The rest are still being checked.`,
  D4_3_N: (pack: string, n: number) => `${pack}: ${n} of its files are checked and ready. The rest are still being checked.`,
  D4_4: "Everything’s checked and ready.",
  W1B_REST: "The other models’ files are still being checked. Nothing there downloads yet.",
  D4_3_REST: "Everything else is still being checked. Nothing there downloads yet.",
  ROW_READY: "Checked; ready to download.",
  ROW_DL_FILE: "Download file",
  PACK_ROW_READY: (n: number) => `All ${n} of its files are checked and ready.`,
  PACK_DL_FILES: "Download files",
  ROW_SEE_MISSING: "See what’s missing →",
  G1_NOTIFY: "Tell me when it’s checked",
  G1_NOTIFY_ARROW: "Tell me when it’s checked →",
  // C18-N4…N6 (cited byte-identical): the withheld panel's "what's missing" triplet + next step
  C18_MISSING: "What’s missing:",
  C18_MANIFEST: "File manifest: not final",
  C18_FILES: (n: number) => `Downloadable files: ${n} confirmed`,
  C18_RUNPLAN: "Run plan: not tested",
  C18_NEXT: "What happens next: when the file list is final, the download button appears here.",
  C18_SEE: "See what we know",
  // BHD-DESK-N1 (SUPERSEDES the D2-B3 parked card) — renders while the notify backend is PARKED.
  // Collects nothing, sends nothing; the quote cites W2-B-ROW-READY (ROW_READY) byte-identical.
  N1_HEAD: "We can’t tell you yet.",
  N1_BODY: "There’s no way to be told automatically. Nothing here takes your email. Come back to Discover: the row will read “Checked; ready to download.” when it’s ready.",
  // BHD-DESK-N2 (wired branch) — renders ONLY iff NOTIFY_WIRED (convergence.ts). Two-email contract cites C18-E1/E2/E3/S6.
  N2_HEAD: "Hear when it’s ready?",
  N2_EMAIL: "Email address",
  N2_CONTRACT: "We send two emails and nothing else: one to confirm it’s really you, and one when it’s ready. Then we delete your address.",
  N2_FINE: "No account. No tracking. No newsletter.",
  N2_PRIMARY: "Tell me when it’s checked",
  N2_PENDING_HEAD: "Check your inbox",
  N2_PENDING_BODY: (email: string) => `We sent a confirmation to ${email}. Click the link inside.`,
  // BHD-DESK-SB-1 (SUPERSEDES D4-4-HOME-NAME on desktop STATE-B (d)) + BHD-DESK-SB-2 (quiet line under it)
  SB_1: "Everything’s checked and ready to download.",
  SB_2: "Nothing here is on your Mac yet. Tap Download to bring one down.",
  // BHD-DESK-LW-1 — long-wait withheld row (first-seen > LONG_WAIT_DAYS). No ETA, no progress, no notify promise.
  LW_STATUS: "Still being checked.",
  LW_SEEN: (date: string) => `We first saw this model on ${date}. It’s been a while.`,
} as const;

export const W5 = {
  // ---- F10-1 Settings
  TITLE: "Settings",
  LEDE: "Only a few things need your decision. Everything else, the app handles itself.",
  ROW_DL: "Downloads",
  ROW_DL_MISSING: "drive not connected",
  ROW_UPD: "App update",
  ROW_UPD_ASK: "Ask me first",
  UPTODATE: (version: string, time: string) => `Hugging Bay ${version}. No newer app version is available. Last checked ${time}.`,
  ROW_PRIV: "What this app sends",
  ROW_PRIV_VAL: "See the proof",
  ROW_ABOUT: "About",
  BACK_SETTINGS: "‹ Settings",
  WRITEFAIL_ROW: (old: string) => `Couldn’t save that change. It’s still set to ${old}.`,
  WRITEFAIL_CTRL: (attempted: string, kept: string) => `Couldn’t switch to “${attempted}”. “${kept}” is still on.`,
  TRY_AGAIN: "Try again",
  // ---- F10-2 Downloads detail
  DL_TITLE: "Downloads",
  DL_HERE: "Downloads live here.",
  DL_CARD_SUB: (free: string, total: string) => `Your models live here. ${free} of ${total} free.`,
  DL_MOVE: "Move downloads…",
  DL_GUARD: "You can’t move downloads while a model is running. Quit and reopen the app to unload it first.",
  // The move is refused while a download is still writing.
  DL_GUARD_DOWNLOADING: "You can’t move downloads while a download is in progress. Pause it or let it finish first.", // [LOCKED-CONDITIONAL Winner 2026-09-30 (45)]
  DL_QUIET: "Moving checks every file before the old copies go away. Your models keep working after the move.",
  MOVING: "Moving your downloads…",
  MOVING_N: (n: number, m: number) => `${n} of ${m} files checked`,
  CANCEL: "Cancel",
  MOVED: (name: string) => `Your downloads now live on ${name}. Every file was checked in the move.`,
  MOVEFAIL_HEAD: (dest: string) => `Couldn’t move your downloads to ${dest}.`,
  MOVEFAIL_INTACT: "They’re still on This Mac. Nothing was moved, nothing was lost.",
  MOVEFAIL_FULL: (need: string, dest: string, free: string) => `Your downloads need ${need}. ${dest} has ${free} of free storage.`,
  MOVEFAIL_UNWRITABLE: "Hugging Bay can’t write to that folder.",
  MOVEFAIL_INTERRUPTED: "The move was interrupted.",
  MOVEFAIL_KEEP: "Keep them on This Mac",
  LOWSPACE_HEAD: "Running low on room.",
  LOWSPACE_SUB: (program: string, need: string, free: string) => `${program} needs ${need}. This Mac has ${free} of free storage. The download waits until there’s room.`,
  LOWSPACE_BTN: "Make room",
  CHATS_STAY: "Your chats stay. They’re small, and they’re never deleted to make room.",
  // ---- F10-3 Updates detail
  UPD_TITLE: "App update",
  UPD_WHEN: "When a new version of Hugging Bay is ready:",
  UPD_CHECK: "Check for app update",
  UPD_OFFLINE: "Couldn’t check for an app update. You’re offline.",
  UPD_METERED: "Updates paused. You’re on a metered connection.",
  UPD_WHATSNEW: "What’s new in this version ›",
  UPD_SERVERDOWN: "Couldn’t reach the update server.",
  UPD_INTACT: "You’re still on the version you had. Everything works as before.",
  // W2-U1 (SUPERSEDES G3-U1a/b/c) — Updates new state, mechanism-honest
  UPD_NEW_HEAD: (version: string) => `Hugging Bay ${version} is out. Yours still works exactly as before.`,
  UPD_NEW_BODY: "Getting it is one download from our website. Nothing here installs on its own.",
  // W1-UPD-1 — the preference is one plain line (no install option until the signed updater ships)
  UPD_PREF_LINE: "Ask me first. You’ll see a message when a new version is ready. Nothing changes until you download it yourself.",
  // DA-15 — "Check for updates now" in progress (always resolves: up to date · W2-U1 · N-W5-6)
  UPD_CHECKING: "Checking for app update…",
  UPD_CHECKING_Q: "This usually takes a few seconds.",
  UPD_NEW_BTN: "Download the app update from our website",
  // GAP 3 · G3-AD Advanced door interim (SUPERSEDES C-C5's body) + G3-D / G3-E interim details
  ADV_TITLE: "Advanced settings are for developers.",
  ADV_LOCAL: "Local server",
  ADV_API: "API endpoint",
  ADV_LOCAL_HINT: "OpenAI-compatible API",
  ADV_API_HINT: "Routes and auth",
  ADV_NOT_IN: "Not in this version",
  ADV_NEVERMIND: "Never mind",
  ADV_A11Y: "Accessibility",
  A11Y_TITLE: "Accessibility",
  A11Y_LEDE: "Text size, motion, and focus ring. Saved on this Mac only.",
  A11Y_TEXT: "Text size",
  A11Y_TEXT_HINT: "Makes in-app text a little larger.",
  A11Y_TEXT_DEFAULT: "Default",
  A11Y_TEXT_LARGE: "Larger",
  A11Y_MOTION: "Motion",
  A11Y_MOTION_HINT: "Turn off animations in the app.",
  A11Y_MOTION_SYSTEM: "Match system",
  A11Y_MOTION_ON: "Reduce motion",
  A11Y_MOTION_OFF: "Allow motion",
  A11Y_FOCUS: "Keyboard outline",
  A11Y_FOCUS_HINT: "Keyboard focus outline on buttons and links.",
  A11Y_FOCUS_DEFAULT: "Default",
  A11Y_FOCUS_STRONG: "Strong",
  BACK_ADVANCED: "‹ Advanced",
  LS_BODY: "The local API uses 127.0.0.1 and is off by default.",
  LS_TOGGLE: "Local API",
  LS_ON: "On",
  LS_OFF: "Off",
  LS_ENDPOINT: "Base URL",
  LS_TOKEN: "Use Authorization: Bearer and the token copied below.",
  LS_COPY: "Copy URL and token",
  LS_COPIED: "Copied",
  LS_CLIENTS: "Recent connections",
  LS_NO_CLIENTS: "No clients connected right now.",
  LS_STARTING: "Starting the listener on 127.0.0.1…",
  API_BODY:
    "GET /v1/models and POST /v1/chat/completions (JSON or SSE stream). Bearer token required. Binds to 127.0.0.1 only. Unknown paths return 404 with code unknown_route.",
  CLOSE: "Close",
  // ---- Model updates (S3b)
  MU_TITLE: "Model updates",
  MU_LEDE: "New versions of your models. Nothing changes unless you say so.",
  MU_AVAIL: (name: string, size: string) => `A newer ${name} is ready. It’s a ${size} download.`,
  MU_AVAIL_2: "We’ll download it and check it arrived in one piece.",
  MU_AVAIL_3: "You can keep chatting with the one you have until the new one is ready. Nothing changes unless you tap Update.",
  MU_UPDATE: "Download model update",
  MU_NOTNOW: "Not now",
  MU_DOWNLOADING: "Downloading the new version…",
  MU_KEEP_CHATTING: "You can keep chatting with the one you have.",
  // W2-B4 (SUPERSEDES C-B4)
  MU_READY: (name: string) => `The new ${name} is downloaded and checked. Ready when you are.`,
  MU_READY_BODY: "The old one keeps answering until you switch.",
  MU_USE_NEW: "Use the new one now",
  MU_KEEP_OLD: "Keep the old one",
  MU_BACKUP: (name: string) => `The old ${name} stays as backup until the new one is checked.`,
  MU_BACKUP_2: "A new version gets its own check. The old check doesn’t carry over.",
  MU_FAILED: (name: string) => `The ${name} update didn’t go through.`,
  MU_FAILED_2: "You’re still on the one you had. Everything works as before.",
  MU_EMPTY: "No models yet. When you have one, its updates appear here.",
  // ---- F10-5 Privacy (gate CLOSED — the default ship state)
  PRIV_TITLE: "What this app sends.",
  PRIV_LIST: "See the full list",
  PRIV_LIST_HEAD: "The full list, generated from the real network layer",
  // The separate receipt page (`See what went where`, L-W5-22 first half) is RETIRED:
  // the journal renders inline under the list (W3-J1/J3). Its "everything the app
  // sent" tie line was an unverified completeness claim — gone with it.
  PRIV_COPIED: "Copied.",
  PRIV_COPY_FAIL: "Couldn’t copy that.",
  // W3-J1 (gate-OPEN) — journal section header (relocated L-W5-23) + action (L-W5-22 second half)
  PRIV_J1_HEAD: "A complete, timestamped list of everything the app has sent.",
  PRIV_COPY_LOG: "Copy log",
  // W3-J2 (gate-OPEN + empty journal only)
  PRIV_J2_EMPTY: "No entries yet. The app hasn’t reached the internet since install.",
  // W3-J3 (gate-CLOSED — the default ship state until the P1-15 test passes)
  PRIV_J3_INTRO: "What the app is built to send:",
  PRIV_J3_HEAD: "A list of what the app has sent:",
  PRIV_J3_FLAG: "This log couldn’t be fully checked. It may be missing entries.",
  // W3-J1 journal kind labels (singularized G2-2 kinds); an unknown kind renders raw
  PRIV_KIND_LABEL: { "update-check": "Update check", catalog: "Model list", "serve-check": "Download check", download: "Download", "fingerprint-lookup": "Fingerprint lookup", "crash-report": "Crash report" } as Record<string, string>,
  // GAP 2 · G2-1 (SUPERSEDES C-B6) — TRUE iff the journal's kind vocabulary is EXACTLY these six
  PRIV_G2_BODY: "The app reaches the internet for six things: update checks, the model list, download checks, the downloads you start, fingerprint lookups you ask for, and crash reports you choose to send. That’s the whole list.",
  // GAP 2 · G2-2 full-list rows (SUPERSEDES L-W5-42) — one row per journal kind, generated from the kind set
  // [LOCKED Winner 2026-09-30 re-lock: "once a day" → "when you ask"] True while the daily
  // check is off (release flags off). PRIV_ROW_UPDATE_DAILY renders instead once the flags
  // arm the daily check; that variant needs its own lock (flagged).
  PRIV_ROW_UPDATE: (version: string) => `Update checks. When you ask, to our update server: “is there a newer version than ${version}?”`,
  PRIV_ROW_UPDATE_DAILY: (version: string) => `Update checks. Once a day, to our update server: “is there a newer version than ${version}?”`, // [NEEDS LOCK] armed-flag variant
  // BHD-DESK-SW-1 (= B13-G2-2-ROW2). TRUE: desktop search words travel with the program-list
  // request (catalog.rs fetch_catalog appends &q=, journaled as the `catalog` kind).
  PRIV_ROW_CATALOG: "Model list. When you open Discover, choose your first model, or finish the three questions: “what’s in the model list right now?” When you search, your search words are sent with the request.",
  // [LOCKED Winner 2026-09-30 re-locks: appended clauses; dash normalized per Part C]
  PRIV_ROW_SERVE: "Download checks. Before a download starts and when a download can’t reach the server: “is this file ready?”",
  PRIV_ROW_DOWNLOAD: "Downloads. When you tap Download and to finish one you started: the model files come down to this Mac.",
  PRIV_ROW_FINGERPRINT: "Fingerprint lookups. When you tap Look it up by fingerprint: this file’s SHA-256 fingerprint, to find it in the catalog. The file, its name, and its folder path stay on this Mac.",
  PRIV_ROW_CRASH: "Crash reports. When you turn this on and tap Send report: the redacted entry you previewed, to help fix crashes.",
  PRIV_TAIL: "That’s the whole list. No analytics, no trackers.",
  BACK_PRIVACY: "‹ Privacy",
  CRASH_TITLE: "Crash reports",
  CRASH_LEDE: "Preview a saved report before sending it.",
  CRASH_PRIVACY: "Sent reports are kept for 30 days.",
  CRASH_TOGGLE: "Allow sending crash reports",
  CRASH_ON: "On",
  CRASH_OFF: "Off",
  CRASH_EMPTY: "No local crash log entries yet.",
  CRASH_PREVIEW_HEAD: "This is exactly what would be sent:",
  CRASH_SEND: "Send report",
  CRASH_SENT: "Sent",
  CRASH_ENABLE_FIRST: "Turn on Allow sending crash reports first.",
  CRASH_SEND_FAIL: "The report did not send.",
  CRASH_OPEN: "Crash reports",
  // BHD-DESK-SYNC-1 (SUPERSEDES I2-G2-2A-6) — renders ONLY iff SIGN_IN_SHIPS and the network layer
  // knows a library-sync kind. Sign-in is HELD in v1 (FC-W5-2 Branch B) → dormant.
  PRIV_ROW_SYNC: "Library sync. While you’re signed in: your saved models follow you to any device you sign in on. Your saved answers stay on this device.",
  // BHD-DESK-GC-1 — the slim first-run card at gate-CLOSED (no tail: `That’s the whole list.` never renders at gate-CLOSED)
  PRIV_GC_CARD: "The app reaches the internet for six things: update checks, the model list, download checks, the downloads you start, fingerprint lookups you ask for, and crash reports you choose to send.",
  // ---- F10-6 About
  ABOUT_TITLE: (version: string) => `The Hugging Bay · ${version}`,
  // W1-ABOUT-2 (L-W5-28/29 "Built on Jan" KILLED — verified false against Tauri + llama.cpp)
  ABOUT_BUILT: "Built with Tauri. Models run on this Mac with llama.cpp.",
  // W1-ABOUT-3 — renders ONLY if a LICENSE file ships in the bundle
  ABOUT_LICENSE: "Read the license",
  ABOUT_ACCOUNT: "Account",
  ABOUT_CHECK: "Check for app update",
  ABOUT_REMOVING: "Removing Hugging Bay",
  ABOUT_UNINSTALL: (size: string) => `Removing Hugging Bay? Your downloaded models (${size}) stay on this Mac until you delete them.`,
  ABOUT_SHOW_WHERE: "Show where",
  BACK_ABOUT: "‹ About",
  // Account — local-first (FC-W5-2: sign-in is not real in this version)
  ACCT_TITLE: "Account",
  ACCT_LOCAL_1: "No Hugging Bay account is needed.",
  ACCT_LOCAL_2: "Your local models and library work without one. Connect AI provider accounts in Team when you want to use them.",
  ACCT_ROW_LOCAL: "No Hugging Bay account needed",
  // ---- F9 banner (in-app install is NOT wired in this build — see updates.rs)
  // W5-F9 (SUPERSEDES f9-available copy). The install-flow states (restart / downloading %) are
  // DORMANT until a signed updater ships — their strings are not in the build.
  F9_AVAILABLE: "A Hugging Bay app update is ready.",
  F9_SUB: "One download from our website. Nothing installs on its own.",
  F9_DOWNLOAD: "Download the app update",
  F9_NOT_NOW: "Not now",
  // ---- app-wide
  OFFLINE_HEAD: "You’re offline.",
  OFFLINE_SUB: "This Mac still has everything. Your models and chats work as before. New downloads and update checks wait until you’re back.",
  OFFLINE_QUIET: "The app, your downloads, and your chats all live on this Mac already.",
  DISKFULL_HEAD: "Your disk is nearly full. The download is waiting.",
  DISKFULL_SUB: (name: string, size: string, free: string) => `${name} needs ${size}, but this Mac has ${free} of free storage.`,
  DISKFULL_BTN: "Free up space",
  ENGINE_HEAD: "Hugging Bay can’t run models right now. Its engine is missing.",
  ENGINE_SUB: "Your downloads and chats are fine. Only running models needs it. The engine comes from Hugging Bay itself; it may have been removed by a cleanup app, or its first download didn’t finish.",
  ENGINE_BTN: "Download the engine again",
  // corrupt DB (D11 v2)
  CDB_HEAD: "Your library list couldn’t be read. Let’s rebuild it.",
  CDB_1: "We look through the folder your models are in.", // [LOCKED Winner 2026-09-30 re-lock]
  CDB_2: "Every model found comes back on the list.",
  CDB_3: "Nothing gets deleted. Your models stay exactly where they are.",
  CDB_BTN: "Rebuild my list",
  CDB_REPAIR: "Try to repair",
  CDB_PROG: "Rebuilding your list…",
  CDB_PROG_SUB: "Scanning your Downloads folder. Nothing is being deleted.",
  CDB_DONE: (n: number) => `We found ${n} models in your folder.`,
  CDB_DONE_SUB: "Your library is back, exactly as it was.",
  CDB_BACK: "Back to Hugging Bay",
  CDB_REPAIR_FAIL: "That didn’t work. The list still can’t be read. Rebuilding is the next step.", // [BUILD-DRAFT]
} as const;

/**
 * Hugging Bay Runtime: Settings, Local server (runtime_server). [BUILD-DRAFT]
 * Plain words only. Jev (jev-1.13.0) 2026-10-19: BODY clear 0.79, NO_MODELS clear 0.82,
 * live line clear 0.79, TOGGLE kept as specified (Jev preferred “Turn on the local server…”).
 */
export const RT = {
  TITLE: "Local server",
  BODY: "Your own agents and tools can use a model on this computer. Only apps on this computer can connect, and each one needs the key below. Prompts sent here stay on this computer.",
  TOGGLE: "Let apps on this computer use your models",
  ON: "On",
  OFF: "Off",
  STARTING: "Starting…",
  MODEL: "Model",
  NO_MODELS: "Download a model first. Only models this app downloaded and checked are offered here.",
  ADDRESS: "Address",
  KEY: "Key",
  COPY_ADDRESS: "Copy address",
  COPY_KEY: "Copy key",
  COPY_EXAMPLE: "Copy example",
  COPIED: "Copied",
  TRY: "Try it",
  PYTHON: "Python (OpenAI SDK)",
  ACTIVE_NONE: "No requests right now.",
  ACTIVE: (n: number) => (n === 1 ? "1 request right now." : `${n} requests right now.`),
  LOADING: "Loading the model…",
  IDLE: "The model loads when the first request arrives.",
  SLOTS: (n: number) => `Answers up to ${n} requests at once.`,
  SWARM_CONCURRENCY: "Swarm concurrency",
  SWARM_CONCURRENCY_HELP: (cap: number) => `How many local agent requests may run at once (1 to ${cap}). The server may use fewer when memory is tight. Saving restarts the local server and ends active requests.`,
  SWARM_CONCURRENCY_SAVE: "Save concurrency",
  PORT: "Port",
  PORT_SAVE: "Use this port",
  SHOW: "Show",
  HIDE: "Hide",
  COPY: "Copy",
  NEW_KEY_Q: "Make a new key?",
  NEW_KEY_KEEP: "Cancel",
  NEW_KEY: "Make a new key",
  NEW_KEY_NOTE: "Apps using the old key will stop working until you give them the new one.",
  GUIDE: "Use Hugging Bay with your agents",
  GUIDE_BACK: "‹ Local server",
  GUIDE_BODY: "Most tools that work with the OpenAI API can use the address below. Use the key as their API key. Prompts sent here stay on this computer.",
  GUIDE_LIMITS: "Text only for now. Tool calling and images are not supported yet.",
  CLOSE: "Close",
  BACK: "‹ Advanced",
} as const;
