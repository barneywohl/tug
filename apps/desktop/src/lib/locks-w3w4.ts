/**
 * W3 + W4 copy locks — byte-exact from APP_LOCKS.md §3, §4, §7 (Cycle A),
 * §8 (Cycle B), §9 (Cycle C).
 *
 * VERBATIM LAW (handoff §2.2): copied character-for-character. Typography:
 * ’ = U+2019, — = U+2014, → = U+2192, ✓ = U+2713, … = U+2026, ▸ = U+25B8,
 * ● = U+25CF, ○ = U+25CB, ■ = U+25A0. Never ASCII lookalikes.
 *
 * Mac-worded [EXACT] strings carry the {machine} slot — `applyMachineSlot`
 * (strings.ts) substitutes "this PC" on Windows mechanically at render.
 * Slots like {model}/{name}/{fits} bind live — never hardcoded here.
 */

export const W3 = {
  // 3.1 F6 chat surface
  L01: "What do you want to ask?",
  L02: "Ask anything…",
  L02_FOLLOWUP: "Ask a follow-up…",
  L03: "Not sure where to start? Try one question. That’s the whole test. Try: “Explain photosynthesis like I’m five.”",
  L04: "Runs on this Mac",
  L04_CLUSTER: "Runs across paired computers",
  L05: "Not a fact-checker. Not a search engine. It can be confidently wrong.",
  L06_A: "The model runs on this computer. It answers using the file you downloaded. No account, no sign-in.",
  L06_A_CLUSTER: "The model runs across paired computers on this network.",
  L06_B: "Your chats are saved on this Mac.",
  L06_DELETE: "Delete this chat",
  L07_A: "You don’t have any models yet.",
  L07_B: "A model is what you chat with. Pick one and download it.",
  L07_ACTION: "Find a model",
  L08: "Stopped. The answer is incomplete.",
  L08_ACTION: "Try again",
  L09_COPY: "Copy",
  L09_SEP: " · ",
  L09_TRY: "Try again",
  SHOW_THINKING: "How it got there",
  HIDE_THINKING: "Hide how it got there",
  THINKING: "Thinking…",
  THINKING_ONLY: "The model only shared its thinking.",
  L10: "Choose what to chat with",
  L11: (name: string) => `Starting ${name}…`,
  L12_A: (model: string) => `${model} stopped unexpectedly.`,
  L12_B: "Your chat is still here. Nothing you wrote is lost.",
  L12_ACTION: "Start it again",
  L12_QUIET: "Choose a different model",

  // 3.2 F8 engine/running states
  L14: (model: string) => `● ${model} is running`,
  // [LOCKED Winner 2026-09-30 (50) L15 re-lock] {eta} is recomputed live from the engine's
  // real load-progress callbacks (chatMachine.ts earnedEtaSeconds), never a constant.
  L15: (model: string, eta: number) => `● Getting ${model} ready. About ${eta} seconds.`,
  L15_NO_NUMBER: (model: string) => `● Getting ${model} ready`,
  L16_A: "Loading the file into memory…",
  L16_B: "Warming up…",
  L16_CANCEL: "Cancel",
  L17: "Taking longer than expected. Still working.",
  L19: "Reply time varies by model and question.",
  L20_GPU: "Running on your Mac’s graphics chip.",
  L20_CPU: "Running on your Mac’s main chip.",
  // Measured on this machine (engine/backend_choice.rs): the CPU beat the GPU.
  L20_CPU_FASTER: "Running on your Mac’s main chip. Here it measured faster than the graphics chip.",
  L21: "Reply time varies by model and question.",
  // W5-OOM (SUPERSEDES L-W3-22's persistence clause — "safe" is banned for persistence, C-C1/C-A3b)
  L22_A: (model: string) => `${model} ran out of memory and stopped.`,
  L22_BODY: "Your chats are still here. The stop didn’t lose anything you wrote.",
  L22_ACTION: (fits: string) => `Switch to ${fits}`,
  L22_B: (fits: string) => `${fits} is another model estimated to fit in memory.`,
  L22_QUIET_1: (model: string) => `Try ${model} again`,
  L22_QUIET_2: "What happened?",
  L23_RUNNING: (name: string, purpose: string) => `${name} · ${purpose}. ● Running now`,
  L23_FITS: (name: string, purpose: string) => `${name} · ${purpose}. Estimated to fit in memory`,
  L23_UNKNOWN: (name: string, purpose: string) => `${name} · ${purpose}. Memory fit not established`,
  L23_TOOBIG: (name: string, purpose: string) => `${name} · ${purpose}. Too big for your Mac`,
  L24_A: (name: string, gb: number, machineGb: number) =>
    `${name} needs about ${gb} GB of memory to run. Your Mac has ${machineGb} GB.`,
  L24_ACTION: (fits: string) => `Use ${fits} instead`,
  L24_QUIET: "Close",
  L25: "Running on your Mac’s main chip today. A little slower than usual.",
  // L-W3-26 re-locked by C-C1 (Cycle C): "still here" clause.
  L26: (model: string) =>
    `Replies are slow right now. ${model} is using almost all of this Mac’s memory. (Memory is the space your Mac uses to think while it works.) Your chats are still here. Nothing is lost.`,
  L26_ACTION: (fits: string) => `Try ${fits} instead`,
  L27: (model: string) =>
    `${model} stopped unexpectedly. Welcome back. Your chat is intact: everything it wrote is saved, and you can pick up right where it stopped.`,
  L28: "The app closed unexpectedly last time. Nothing moved, everything’s as you left it.",
  PA1: "Keep this answer.",
  PA3: "Save this answer →",
  PA4: "Try a different model",
  PA6: "✓ Saved to your library.",
  PA7: "See your library",

  // 3.3 app-new
  NEW01: "No reply text yet. You can stop and try another model.",
  NEW01_SLOW: "No reply text yet. You can stop and try another model.",
  // L-W3-NEW-02 superseded by C-A3b.
  CA3B: "No new reply text for over 30 seconds. You can wait or stop.",
  NEW03: "Your chats are saved automatically. But answers get buried in long threads. Save this one and it’s easy to find in your library.",
  NEW04_INDICATOR: "○ No model running",
  NEW04_STATUS: "Choose a model to start chatting.",
  NEW04_ACTION: "Choose a model",
  NEW05: "You’re offline. Browsing models needs the internet. Your downloaded models work fine.",
  NEW07: "Chat deleted.",
  NEW07_ACTION: "Undo",
  ANSWERING: "Answering…",
  STOP: "■ Stop",
  SWITCHER_MORE: "Get more models",
  SWITCHER_CURRENT: "● Chatting with this one",

  // Cycle A
  CA1: "You can cancel and choose another model.",
  CA3A: (n: number) => `${n} seconds so far…`,
  CA5B_A: (name: string) => `${name} couldn’t start.`,
  // [LOCKED Winner 2026-09-30 (53)] plain cause line; renders only when the crash came before
  // the program was ever ready (a crash mid-reply did start, so it never says this).
  L53_COULDNT_START: "The model couldn’t start.",
  // Report the runtime signal, not model-specific memory use, reply speed, or a promised fix.
  // On macOS, runtime.rs uses kernel warn/critical and clears at normal. If that signal is
  // unavailable, available-memory hysteresis enters below 8 % and clears above 15 %.
  L58_PRESSURE: "This Mac is reporting memory pressure.",
  L58_ADVICE: "Try closing other apps to free memory.",
  // [LOCKED Winner 2026-09-30 (52)] no-engine build state only.
  L52_NO_ENGINE: "This copy of the app can’t run models yet. Nothing was changed.",
  CA5B_B: "The file itself is fine. It passed its check. The app hit a problem opening it.",
  CA5B_ACTION: "Try again",
  CA5B_QUIET: "Choose a different model",
  CA5B_QUIETER: "If it keeps happening, restart the app.",
  // Cycle B
  CB2: (next: string) => `Your conversation stays. ${next} picks up from here.`,
  // W2 60s stalled-wait (W3 proposal §5 W2 build spec)
  STALLED_WAIT: (name: string) => `Starting ${name}… it’s taking a while.`,
  STALLED_WAIT_QUIET: "Choose a different model",
  // W13 library-write failure (W3 proposal §5 W13)
  SAVE_FAILED: "Couldn’t save. Try again.",
  // DA-12a / DA-12b — context fill (drop-oldest policy; threshold binds the engine's measured fill)
  DA12A: (name: string) => `This chat is getting long. ${name} will start forgetting the beginning soon.`,
  DA12_FRESH: "Start a fresh chat",
  DA12B: (name: string) => `This chat is getting long. ${name} is now forgetting the beginning.`,
  DA12B_KEEP: "Keep going anyway",
  // W26 — designed, not yet copy-locked (W3 proposal §5 W26 failures)
  ANSWER_CHAT_GONE: "That chat is gone. The answer is still here.",
} as const;

export const W4 = {
  // 4.1 header
  LIB_A1: "The models and answers you save live here. On this device.",
  LIB_A2: "Save a model or an answer and it lives here, ready to open. No account needed.",
  METER: (used: string, total: string) => `${used} of ${total}`,
  LIB_A4: "Saved models",
  LIB_A5: "Saved answers",
  L9: "Add a file I already have…",
  L10: "Recently added ▾",
  L10_A11Y: "Sort saved models: Recently added ▾",
  ROW_META: (size: string, date: string) => `${size} · Added ${date}`,
  ROW_CHAT: "Chat",
  ROW_DELETE: "Delete",
  ROW_RENAME: "Rename",
  SIZE_UNKNOWN: "We can’t show this file’s size. It’s unknown, but everything else works.",
  // 4.2 answers shelf
  LIB_A6: "No saved answers yet. Save one from any chat and it lands here.",
  LIB_A7_META: (program: string, time: string) => `Answered by ${program} · ${time}`,
  LIB_A8_OPEN: "Open →",
  LIB_A8_DELETE: "Delete",
  // DA-14 — delete the running model (inline, never a modal)
  DA14_Q: (name: string) => `Delete ${name} while it’s running?`,
  DA14_B: "That stops the model here. Your chat stays, and you can put the model back from Recently deleted.",
  DA14_GO: "Stop and delete",
  DA14_KEEP: "Keep it",
  // 0.2.115 A-stop-delete: a visible Stop for the running model; delete stops first.
  ROW_STOP: "Stop",
  ROW_STOPPING: "Stopping…",
  STOP_TIMEOUT: "The model is still stopping. Wait a moment, then try again.",
  RD_STOP_FIRST: "A model is running, so Tug can’t delete this file yet. Stop the model, then delete it.",
  RD_STOP_AND_FOREVER: "Stop and delete forever",
  // 4.3 recently deleted
  RD_H: "Recently deleted",
  RD_INTRO: "Deleted models and answers wait here. They never expire. Remove them for good whenever you’re ready.",
  RD_PUT_BACK: "Put back",
  RD_FOREVER: "Delete forever",
  RD_META_MODEL: (date: string) => `Deleted ${date}`,
  RD_META_ANSWER: (date: string) => `Deleted ${date} · saved answer`,
  // 4.5 empty / loading / error
  EMPTY_H: "Your library is empty.",
  EMPTY_B: "A model is the AI itself. Download one and it lives here. Then you can chat with it on this device.",
  EMPTY_Q: "Answers you save will appear here too. Save one from any chat and it lands here.",
  EMPTY_ACTION: "Browse models →",
  LOADING_H: "Getting your library ready…",
  LOADING_Q: "Measuring file sizes…",
  ERROR_H: "Couldn’t open your library.",
  ERROR_B: "Your models and answers are still on this device. The app couldn’t read its own list.",
  ERROR_ACTION: "Try again",
  // C-B3 rename
  CB3_LABEL: "Model name",
  CB3_QUIET: "This only changes the name you see. The file itself is untouched.",
  CB3_SAVE: "Save",
  CB3_CANCEL: "Cancel",
  // 4.6 answers section
  ANS_H: "Answers",
  ANS_LEDE: "Plain answers to common questions. In everyday words.",
  ANS_QUIET: "Stuck? Start here. Each card links straight to where you go next.",
  ANS_1_Q: "Which model should I get for my computer?",
  ANS_1_A: "Answer 3 questions and we’ll point you to one model to look at. Or give you an honest answer about what’s missing.",
  ANS_1_LINK: "Find your model →",
  ANS_2_Q: "Can I use it without the internet?",
  ANS_2_A: "Models that can chat in this app run on this device. Finish downloading the model and required setup before going offline.",
  ANS_3_Q: "Will this cost me anything?",
  ANS_3_A: "The app has no subscription. Check the model’s license and download source for any conditions or charges.",
  ANS_4_Q: "What if my computer is old or slow?",
  ANS_4_A: "Start with the smallest model. If it opens and answers, you’re good. The catalog says what each model needs.",
  ANS_4_LINK: "Browse the catalog →",
  // 4.7 downloads
  DL_H: "Downloads",
  RAIL: ["Getting", "Checking", "Ready"] as const,
  GETTING: (pct: number, done: string, total: string) => `Downloading; ${pct}% · ${done} of ${total}.`,
  GETTING_ETA: (eta: string) => `About ${eta} left.`,
  GETTING_Q: "Pause any time. It picks up where it stopped.",
  GETTING_PAUSE: "Pause",
  CHECKING_A: "Downloaded; checking the file…",
  CHECKING_B: "This usually takes a few seconds.",
  READY_A: "✓ Checked on this Mac. This is the file we expected.", // Winner-approved scope: names the machine that ran the match
  READY_B: "That proves the file arrived unchanged, not that it is safe or supports chat.",
  READY_ACTION: "Open in Library →",
  READY_REVEAL: "Reveal in Finder",
  READY_DELETE: "Delete",
  PAUSED: "Paused. It picks up where it stopped.",
  PAUSED_ACTION: "Resume",
  FAILED_H: "Couldn’t finish the download.",
  FAILED_RESUMABLE: (reason: string) => `${reason}. Nothing was lost.`,
  FAILED_ACTION: "Try again",
  FAILED_REASON_UNKNOWN: "We don’t know why it stopped.",
  // [DRAFT] offline — challenges the APP_SPEC [EXACT]; founder call open.
  OFFLINE_DRAFT: "Waiting for a connection. It’ll pick up where it stopped on its own.",
  OFFLINE_DRAFT_Q: "Nothing you need to do.",
  OFFLINE_EXACT: "You’re offline. The download is paused. It’ll continue when you’re back.",
  UNWATCHED_Q: "Added from a file you already had",
  UNWATCHED_B: "The app didn’t download this file, so there’s no progress to show. But it can check the file arrived in one piece.",
  UNWATCHED_ACTION: "Check it",
  UNWATCHED_NO_FP: "We can’t check this file. We don’t have its fingerprint.",
  // [NEEDS LOCK] (ship audit 2026-09-30): an imported file's honest check state on its
  // Library row. "Checked"/"Doesn’t match" only after a REAL comparison with the
  // catalog’s published SHA-256; otherwise "Not checked". The SHA is computed on this Mac.
  IMPORT_CHECKED: "Checked",
  IMPORT_MISMATCH: "Doesn’t match",
  IMPORT_NOT_CHECKED: "Not checked",
  IMPORT_SHA: (sha: string) => `SHA-256: ${sha}`,
  INTERRUPTED_A: "The app closed during this download.",
  INTERRUPTED_B: "Picking up where it stopped…",
  DL_EMPTY: "Nothing downloading right now.",
  DL_EMPTY_ACTION: "Browse models",
  // Cycle A
  CA5A_A: (pct: number) => `The download keeps stopping at ${pct}%.`,
  CA5A_B: (done: string, total: string) => `What’s saved is safe; ${done} of ${total}, nothing lost.`,
  CA5A_C: "The connection isn’t holding. If you can, try a different network. Or wait a bit and try again.",
  CA5A_ACTION: "Try again",
  CA5A_QUIET: "Check what’s wrong",
  CA6_H: "Getting the download ready…",
  CA6_B: "Contacting the download server. This usually takes a few seconds.", // I2-3-CN-1
  CA6_QUIET: "Cancel",
  CA7_A: "The download is stuck. It hasn’t moved for a while.",
  CA7_B: (done: string, total: string) => `${done} of ${total} is saved. Nothing is lost.`,
  CA7_ACTION: "Check what’s wrong",
  CA7_QUIET: "Wait and see",
  CA8_A: (done: string, total: string) => `Download stopped; ${done} of ${total} is saved.`,
  CA8_B: "Nothing was deleted. The saved part stays here.",
  CA8_ACTION: "Resume download",
  CA8_QUIET: "Delete the partial file",
  CA9_A: "The download couldn’t finish.",
  CA9_B: (pct: number, done: string, total: string) =>
    `The connection broke at ${pct}%; ${done} of ${total} is saved and safe.`,
  CA9_ACTION: "Try again",
  CA9_QUIET: "Delete",
  CA11_Q: "Speed dipped. Hiding the time estimate until it’s steady again.",
  // Cycle B
  CB8_A: "Queued. Starts when the current download finishes.",
  CB8_B: (a: string, b: string) => `${a} is downloading now; ${b} is next.`,
  // Cycle C
  CC11: "Sent from your phone. Downloading now.",
} as const;
