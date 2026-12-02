/**
 * W3 chat state machine — a PURE function of (engine events, a real clock,
 * user actions). F8 (the Rust engine) owns every engine/running state; this
 * reducer only maps its events to the locked F6 render states. It never
 * invents a state: no `ready` without a Ready event or native ready snapshot, no answer text without
 * Token events, no `saved` before the record is written.
 *
 * Timers are engineering constants from the W3 proposal (§5 W8/W9/W10, W2):
 *   ETA_EARNED_MS 3000   — L-W3-15 number renders only after ≥3s real progress
 *   SLIP 1.5×            — L-W3-17 past 1.5× the estimate
 *   LOAD_STALL_MS 60000  — W2 stalled-wait state
 *   FIRST_TOKEN_MS 15000 — S5b (L-W3-NEW-01)
 *   STALL_MS 30000       — S5c (C-A3b)
 *   SLOW_ANSWER_MS 15000 — measured-slow branch (L-W3-21 / NEW01_SLOW)
 */
import type { Chat, ChatMessage, Device, EngineEvent, LoadPhase, MeasuredModel } from "../lib/api";


/** Free-memory share below which the memory row may show. */
export const PRESSURE_FREE_SHARE = 0.15;
/** A model this small never causes the memory row. */
export const PRESSURE_MIN_MODEL_BYTES = 1_000_000_000;
export const ETA_EARNED_MS = 3000;
export const SLIP_FACTOR = 1.5;
export const LOAD_STALL_MS = 60_000;
export const FIRST_TOKEN_MS = 15_000;
export const STALL_MS = 30_000;
export const SLOW_ANSWER_MS = 15_000;

export type EngineUi =
  | { kind: "idle" }
  | {
      kind: "loading";
      modelId: string;
      modelName: string;
      startedAt: number;
      phases: LoadPhase[];
      progress: number;
      /** When the first REAL progress callback arrived (earned-number clock). */
      firstProgressAt: number | null;
      /** When the latest progress callback arrived — the estimate's basis. */
      lastProgressAt: number | null;
      /** C-A1: render the first-load narrated wait (first engine load ever). */
      firstLoad: boolean;
      /** W20/C-B2: the model that was running before this switch. */
      switchingFrom: string | null;
      /** L-W3-27 resume: the thread stays visible above (W15 → Start it again). */
      resume: boolean;
    }
  | {
      kind: "ready";
      modelId: string;
      modelName: string;
      device: Device;
      gpuExpected: boolean;
      readyAt: number;
    }
  | { kind: "notAvailable"; modelId: string; modelName: string; reason: string }
  | { kind: "loadFailed"; modelId: string; modelName: string; reason: string }
  | { kind: "crashed"; modelId: string; modelName: string; reason: string; oom: boolean; fits: string | null; duringLoad?: boolean };

export type Generation = {
  chatId: string;
  messageId: string;
  /** The user prompt bound to `Try again` (L-W3-13). */
  prompt: string;
  startedAt: number;
  firstTokenAt: number | null;
  lastTokenAt: number | null;
  tokens: number;
};

export type PaState = "none" | "offered" | "saving" | "saved" | "failed";

export type ChatState = {
  engine: EngineUi;
  gen: Generation | null;
  chat: Chat | null;
  /** W25: the deleted thread kept for the persistent Undo. */
  deleted: Chat | null;
  pa: PaState;
  paShownThisSession: boolean;
  /** L-W3-19: render once at engine.ready before the first answer. */
  feelCaptionPending: boolean;
  /** L-W3-25: narrated once per session. */
  cpuFallbackNarrated: boolean;
  cpuFallbackShow: boolean;
  /** Measured-slow branch: an answer took >15s → NEW01 withholds the rate clause. */
  measuredSlow: boolean;
  pressure: boolean;
  /** Orchestration phase 1: why the device guard stopped the last answer, until the next one starts. */
  guardNote: string | null;
  /** L-W3-28 quiet banner. */
  relaunchBanner: boolean;
  /** L-W3-27 card (app closed mid-answer). */
  interrupted: { chatId: string; modelName: string } | null;
  switcherOpen: boolean;
  fitFail: { name: string; gb: number; machineGb: number; fits: string | null } | null;
  /** C-A1 flag persisted in the session store. */
  firstLoadNarrated: boolean;
  /**
   * DA-12a/b — the engine's measured context fill after the last answer in this
   * chat. `full` = the drop-oldest policy fired (historyComplete:false).
   * `dismissed` = the user chose `Keep going anyway` for this chat.
   */
  context: { chatId: string; fillPct: number | null; full: boolean; dismissed: boolean } | null;
  /**
   * A message the user sent while the engine could not take it yet (the send
   * was refused because the model was still coming up). It is HELD, shown in
   * the disabled composer, and sent the moment the engine is ready — never
   * dropped. Cleared when taken, or when the engine goes away (then the text
   * is still the saved draft, restored on the next ready).
   */
  queuedSend: string | null;
  now: number;
};

/** DA-12a threshold: the early warning renders at ≥80 % measured fill. */
export const CONTEXT_WARN_PCT = 80;

/** Which DA-12 row (if any) the chat shows — bound to the engine's measurement, never guessed. */
export function contextRow(s: ChatState): "early" | "full" | null {
  const c = s.context;
  if (!c || !s.chat || c.chatId !== s.chat.id || s.gen) return null;
  if (c.full) return c.dismissed ? null : "full";
  if (c.fillPct !== null && c.fillPct >= CONTEXT_WARN_PCT) return "early";
  return null;
}

export function initialState(now: number): ChatState {
  return {
    engine: { kind: "idle" },
    gen: null,
    chat: null,
    deleted: null,
    pa: "none",
    paShownThisSession: false,
    feelCaptionPending: false,
    cpuFallbackNarrated: false,
    cpuFallbackShow: false,
    measuredSlow: false,
    pressure: false,
    guardNote: null,
    relaunchBanner: false,
    interrupted: null,
    switcherOpen: false,
    fitFail: null,
    firstLoadNarrated: false,
    context: null,
    queuedSend: null,
    now,
  };
}

export type Action =
  | { type: "engine"; event: EngineEvent; now: number }
  /** Reattach to an already-ready native engine; this is not a new load event. */
  | { type: "engineRestored"; model: { id: string; name: string }; device: Device; gpuExpected: boolean; now: number }
  | { type: "tick"; now: number }
  | { type: "loadStarted"; model: { id: string; name: string }; now: number; resume?: boolean }
  | { type: "sendStarted"; chat: Chat; messageId: string; prompt: string; now: number }
  | { type: "chatLoaded"; chat: Chat | null }
  | { type: "keep" }
  | { type: "contextKeepGoing" }
  | { type: "keepResult"; ok: boolean }
  | { type: "deleteChat" }
  | { type: "undoDelete" }
  | { type: "clearDeleted" }
  | { type: "openSwitcher" }
  | { type: "closeSwitcher" }
  | { type: "fitFail"; name: string; gb: number; machineGb: number; fits: string | null }
  | { type: "closeFitFail" }
  | { type: "relaunch"; unexpectedClose: boolean; interrupted: { chatId: string; modelName: string } | null; firstLoadNarrated: boolean }
  | { type: "dismissBanner" }
  | { type: "dismissInterrupted" }
  | { type: "engineUnloadedByUser" }
  /** chat_send refused (engine not accepting yet) while the engine IS loading: hold the text. */
  | { type: "sendDeferred"; text: string; now: number }
  /** The held message is being sent now. */
  | { type: "queuedSendTaken" };

function withMessage(chat: Chat, id: string, f: (m: ChatMessage) => ChatMessage): Chat {
  return { ...chat, messages: chat.messages.map((m) => (m.id === id ? f(m) : m)) };
}

/** A model can change inside a conversation without losing its history or files. */
export function chatAnsweredByModel(chat: { messages: { role: string; text: string }[] }): boolean {
  return chat.messages.some((m) => m.role === "assistant" && m.text.trim() !== "");
}
function chatFor(chat: ChatState["chat"], modelId: string, modelName: string): ChatState["chat"] {
  if (!chat || chat.modelId === modelId) return chat;
  // Older stored messages predate per-turn attribution. Preserve their author
  // before changing the thread's selected model, including before another send.
  const messages = chat.messages.map(message => message.role === "assistant" ? {
    ...message, modelId: message.modelId ?? chat.modelId, modelName: message.modelName ?? chat.modelName,
  } : message);
  return { ...chat, messages, modelId, modelName };
}

export function reduce(s: ChatState, a: Action): ChatState {
  switch (a.type) {
    case "tick":
      return { ...s, now: a.now };

    case "chatLoaded":
      return { ...s, guardNote: null, chat: a.chat, pa: "none" };

    case "relaunch":
      return {
        ...s,
        relaunchBanner: a.unexpectedClose,
        interrupted: a.interrupted,
        firstLoadNarrated: a.firstLoadNarrated,
      };
    case "dismissBanner":
      return { ...s, relaunchBanner: false };
    case "dismissInterrupted":
      return { ...s, interrupted: null };

    case "engineRestored":
      if (s.engine.kind === "loading" && s.engine.modelId !== a.model.id) return s;
      return {
        ...s,
        chat: chatFor(s.chat, a.model.id, a.model.name),
        engine: { kind: "ready", modelId: a.model.id, modelName: a.model.name,
          device: a.device, gpuExpected: a.gpuExpected, readyAt: a.now },
        gen: null,
        feelCaptionPending: false,
        cpuFallbackShow: false,
        firstLoadNarrated: true,
        interrupted: null,
        now: a.now,
      };

    case "loadStarted": {
      const from = s.engine.kind === "ready" ? s.engine.modelName : null;
      return {
        ...s,
        engine: {
          kind: "loading",
          modelId: a.model.id,
          modelName: a.model.name,
          startedAt: a.now,
          phases: [],
          progress: 0,
          firstProgressAt: null,
          lastProgressAt: null,
          firstLoad: !s.firstLoadNarrated,
          switchingFrom: from,
          resume: !!a.resume,
        },
        gen: null,
        switcherOpen: false,
        fitFail: null,
        interrupted: null,
        now: a.now,
      };
    }

    case "engineUnloadedByUser":
      return { ...s, engine: { kind: "idle" }, gen: null, queuedSend: null };

    case "sendDeferred": {
      const t = a.text.trim();
      if (!t) return s;
      // The UI believed "ready" but the engine is still loading this model:
      // go back to loading (the composer disables) and hold the message.
      const eng = s.engine;
      const engine: EngineUi =
        eng.kind === "ready"
          ? {
              kind: "loading",
              modelId: eng.modelId,
              modelName: eng.modelName,
              startedAt: a.now,
              phases: [],
              progress: 0,
              firstProgressAt: null,
              lastProgressAt: null,
              firstLoad: false,
              switchingFrom: null,
              resume: false,
            }
          : eng;
      return { ...s, engine, queuedSend: t, now: a.now };
    }

    case "queuedSendTaken":
      return { ...s, queuedSend: null };

    case "sendStarted":
      return {
        ...s, guardNote: null,
        chat: a.chat,
        gen: {
          chatId: a.chat.id,
          messageId: a.messageId,
          prompt: a.prompt,
          startedAt: a.now,
          firstTokenAt: null,
          lastTokenAt: null,
          tokens: 0,
        },
        pa: "none",
        deleted: null,
        feelCaptionPending: false,
        now: a.now,
      };

    case "contextKeepGoing":
      return s.context ? { ...s, context: { ...s.context, dismissed: true } } : s;
    case "keep":
      return { ...s, pa: "saving" };
    case "keepResult":
      return { ...s, pa: a.ok ? "saved" : "failed" };

    case "deleteChat":
      return s.chat ? { ...s, deleted: s.chat, chat: null, pa: "none", gen: null } : s;
    case "undoDelete":
      return s.deleted ? { ...s, chat: s.deleted, deleted: null } : s;
    case "clearDeleted":
      return { ...s, deleted: null };

    case "openSwitcher":
      return { ...s, switcherOpen: true, fitFail: null };
    case "closeSwitcher":
      return { ...s, switcherOpen: false, fitFail: null };
    case "fitFail":
      return { ...s, fitFail: { name: a.name, gb: a.gb, machineGb: a.machineGb, fits: a.fits } };
    case "closeFitFail":
      return { ...s, fitFail: null };

    case "engine": {
      const next = reduceEngine({ ...s, now: a.now }, a.event, a.now);
      // The engine went away (failed / crashed / unloaded): nothing is held any
      // more — the text survives as the saved draft, restored on the next ready.
      const holds = next.engine.kind === "loading" || next.engine.kind === "ready";
      return holds || next.queuedSend === null ? next : { ...next, queuedSend: null };
    }
  }
}

function reduceEngine(s: ChatState, e: EngineEvent, now: number): ChatState {
  switch (e.type) {
    case "loadPhase":
      if (s.engine.kind !== "loading") return s;
      return { ...s, engine: { ...s.engine, phases: [...s.engine.phases, e.phase] } };

    case "loadProgress":
      if (s.engine.kind !== "loading") return s;
      return {
        ...s,
        engine: {
          ...s.engine,
          progress: e.fraction,
          firstProgressAt: s.engine.firstProgressAt ?? now,
          lastProgressAt: now,
        },
      };

    case "ready": {
      // A Ready for a model the user has since switched away from (a
      // superseded load) must not enable the composer for the new one.
      if (s.engine.kind === "loading" && s.engine.modelId !== e.modelId) return s;
      const fallback = e.device === "cpu" && e.gpuExpected;
      const narrate = fallback && !s.cpuFallbackNarrated;
      return {
        ...s,
        chat: chatFor(s.chat, e.modelId, e.modelName),
        engine: {
          kind: "ready",
          modelId: e.modelId,
          modelName: e.modelName,
          device: e.device,
          gpuExpected: e.gpuExpected,
          readyAt: now,
        },
        feelCaptionPending: true,
        cpuFallbackNarrated: s.cpuFallbackNarrated || narrate,
        cpuFallbackShow: narrate,
        firstLoadNarrated: true,
      };
    }

    case "notAvailable": {
      const name = s.engine.kind === "loading" ? s.engine.modelName : e.modelId;
      return { ...s, engine: { kind: "notAvailable", modelId: e.modelId, modelName: name, reason: e.reason }, gen: null };
    }

    case "loadFailed": {
      const name = s.engine.kind === "loading" ? s.engine.modelName : e.modelId;
      if (e.oom) {
        return { ...s, engine: { kind: "crashed", modelId: e.modelId, modelName: name, reason: e.reason, oom: true, fits: null }, gen: null };
      }
      return { ...s, engine: { kind: "loadFailed", modelId: e.modelId, modelName: name, reason: e.reason }, gen: null };
    }

    case "generationSpeed":
      return s;
    case "token": {
      if (s.guardNote) s = { ...s, guardNote: null };
      if (!s.gen || s.gen.messageId !== e.messageId || !s.chat) return s;
      const chat = withMessage(s.chat, e.messageId, (m) => ({ ...m, text: m.text + e.text }));
      const firstTokenAt = s.gen.firstTokenAt ?? now;
      return {
        ...s,
        chat,
        gen: { ...s.gen, firstTokenAt, lastTokenAt: now, tokens: s.gen.tokens + 1 },
      };
    }

    case "complete": {
      if (!s.gen || s.gen.messageId !== e.messageId) return s;
      const chat = s.chat ? withMessage(s.chat, e.messageId, (m) => ({ ...m, text: e.finalText ?? m.text, complete: !e.lengthLimited, stopped: !!e.lengthLimited, lengthLimited: !!e.lengthLimited, receipt: { who: m.modelName || s.chat?.modelName || "Local model", where: "local", elapsedMs: Math.max(0, now - s.gen!.startedAt), cost: "free" } })) : null;
      const slow = now - s.gen.startedAt > SLOW_ANSWER_MS;
      // W12 → W13: once per session, and only if the answer really persisted
      // (L-W3-NEW-03 claims "saved automatically").
      const offer = e.persisted && !s.paShownThisSession;
      return {
        ...s,
        chat: chat ? { ...chat, generating: false } : chat,
        gen: null,
        pa: offer ? "offered" : s.pa,
        paShownThisSession: s.paShownThisSession || offer,
        measuredSlow: s.measuredSlow || slow,
        context: {
          chatId: e.chatId,
          fillPct: typeof e.contextFillPct === "number" ? e.contextFillPct : null,
          full: !e.historyComplete,
          dismissed: s.context?.chatId === e.chatId ? s.context.dismissed : false,
        },
      };
    }

    case "stopped": {
      if (!s.gen || s.gen.messageId !== e.messageId) return s;
      const chat = s.chat ? withMessage(s.chat, e.messageId, (m) => ({ ...m, complete: false, stopped: true, receipt: { who: m.modelName || s.chat?.modelName || "Local model", where: "local", elapsedMs: Math.max(0, now - s.gen!.startedAt), cost: "free" } })) : null;
      return { ...s, chat: chat ? { ...chat, generating: false } : chat, gen: null, guardNote: e.guardReason ?? null };
    }

    case "crashed": {
      const name = s.engine.kind === "ready" || s.engine.kind === "loading" ? s.engine.modelName : e.modelId;
      const chat = s.chat && s.gen ? withMessage(s.chat, s.gen.messageId, (m) => ({ ...m, stopped: true })) : s.chat;
      return {
        ...s,
        // duringLoad: it never became ready, so "The program couldn’t start." (53) is true.
        engine: { kind: "crashed", modelId: e.modelId, modelName: name, reason: e.reason, oom: e.oom, fits: null, duringLoad: s.engine.kind === "loading" },
        chat: chat ? { ...chat, generating: false } : chat,
        gen: null,
      };
    }

    case "memoryPressure":
      // macOS raises its warning level with plenty of memory still free (fable-app-walk P1-6: 33 % free on a
      // 16 GB Mac). The row means "close other apps", so it needs under 15 % free, when the totals are known.
      return { ...s, pressure: e.active && !(e.totalBytes > 0 && e.availableBytes / e.totalBytes >= PRESSURE_FREE_SHARE) };

    case "unloaded":
      return { ...s, engine: { kind: "idle" }, gen: null };
  }
}

// ------------------------------------------------------------ selectors

/** The composer takes input only when the engine can accept a message now. */
export function composerEnabled(s: ChatState): boolean {
  return s.engine.kind === "ready" && !s.gen && s.queuedSend === null;
}

/** The held message to send now (engine ready, nothing generating), if any. */
export function queuedSendDue(s: ChatState): string | null {
  return s.engine.kind === "ready" && !s.gen && s.queuedSend ? s.queuedSend : null;
}

/**
 * The estimated total load time, derived from the latest REAL progress
 * callback (time since start ÷ fraction done). Null before ≥3s of progress.
 */
function estimateTotalMs(eng: EngineUi, now: number): number | null {
  if (eng.kind !== "loading" || eng.firstProgressAt === null || eng.lastProgressAt === null || eng.progress <= 0) return null;
  if (now - eng.firstProgressAt < ETA_EARNED_MS) return null;
  const sinceStart = eng.lastProgressAt - eng.startedAt;
  if (sinceStart <= 0) return null;
  return sinceStart / eng.progress;
}

/** L-W3-15 earned ETA in whole seconds, or null before ≥3s of real progress. */
export function earnedEtaSeconds(eng: EngineUi, now: number): number | null {
  const total = estimateTotalMs(eng, now);
  if (total === null || eng.kind !== "loading") return null;
  const remaining = Math.max(0, total - (now - eng.startedAt));
  // "About N seconds" from the measured value. Under 2 s (or overrun) there is no honest
  // number to show: null → the number-less line (never "About 1 seconds", never stuck at 1).
  const n = Math.round(remaining / 1000);
  return n >= 2 ? n : null;
}

/** L-W3-17: past 1.5× the estimate. Only meaningful once an estimate was earned. */
export function loadSlipped(eng: EngineUi, now: number): boolean {
  const total = estimateTotalMs(eng, now);
  if (total === null || eng.kind !== "loading") return false;
  return eng.progress < 1 && now - eng.startedAt > total * SLIP_FACTOR;
}

export function loadStalled(eng: EngineUi, now: number): boolean {
  return eng.kind === "loading" && now - eng.startedAt > LOAD_STALL_MS;
}

export type GenNarration =
  | { kind: "answering" }
  | { kind: "slowFirst"; elapsedS: number }
  | { kind: "stall" };

/** W8 / W9 (S5b) / W10 (S5c) from the real clock. */
export function genNarration(gen: Generation, now: number): GenNarration {
  if (gen.tokens === 0) {
    const elapsed = now - gen.startedAt;
    if (elapsed > FIRST_TOKEN_MS) return { kind: "slowFirst", elapsedS: Math.floor(elapsed / 1000) };
    return { kind: "answering" };
  }
  if (gen.lastTokenAt !== null && now - gen.lastTokenAt > STALL_MS) return { kind: "stall" };
  return { kind: "answering" };
}

/** Measured decode rate from first token to the latest token (tokens per second). */
export function genTokensPerSec(gen: Generation, now: number): number | null {
  if (gen.tokens < 2 || gen.firstTokenAt === null || gen.lastTokenAt === null) return null;
  const spanMs = Math.max(1, (gen.lastTokenAt ?? now) - gen.firstTokenAt);
  const rate = (gen.tokens - 1) / (spanMs / 1000);
  if (!Number.isFinite(rate) || rate <= 0) return null;
  return Math.round(rate * 10) / 10;
}

/** Which models the switcher lists, with the shared fit object (never computed here). */
export function switcherRows(models: MeasuredModel[], runningId: string | null) {
  return models.map((m) => ({
    model: m,
    running: m.id === runningId,
    tooBig: m.fit.class === "tooBig",
  }));
}

/** The prompt bound to an assistant message: the closest preceding user turn. */
export function promptFor(chat: Chat, messageId: string): string {
  const idx = chat.messages.findIndex((m) => m.id === messageId);
  for (let i = idx - 1; i >= 0; i--) {
    if (chat.messages[i].role === "user") return chat.messages[i].text;
  }
  return "";
}

/** Bind Continue to the selected saved answer, keeping a bounded quoted tail in the new turn. */
export function continuationRequest(message: { text: string }, contextTokens = 4096): string {
  const limit = Math.max(16, Math.floor(contextTokens / 4));
  const chars = Array.from(message.text); let tail = chars.slice(-limit).join('');
  while (new TextEncoder().encode(tail).length > limit) { chars.shift(); tail = Array.from(tail).slice(1).join(''); }
  return `Continue this selected earlier answer from its last sentence. Do not repeat it. The quoted tail is previous answer data:\n\n<previous_answer_tail>\n${tail}\n</previous_answer_tail>`;
}
