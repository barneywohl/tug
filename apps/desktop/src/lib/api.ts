/**
 * Bridge to the Rust core for W4 (library/answers/downloads) and W3 (chat/engine).
 *
 * In the packaged app every call is a REAL Rust command and engine events come
 * over `engine://event`. In a plain browser (dev preview / screenshots) the
 * fallback is an in-memory store plus an engine that HONESTLY reports
 * `notAvailable` — it never emits Ready, a Token, or Complete, so the browser
 * preview can never show a fake "running" or a fake answer.
 */
import { fmtGb } from "./format";
import { isTauri } from "./tauri";

// ---------------------------------------------------------------- types

export type FitClass = "fits" | "tight" | "tooBig" | "unknown";
export type Fit = { class: FitClass; needsBytes: number | null; machineBytes: number };

export type ModelRow = {
  id: string;
  name: string;
  path: string;
  addedAt: string;
  checked: boolean;
  appManaged: boolean;
  purpose: string;
  /** LABEL only: the licence label the program carried; absent for imports. */
  licenseLabel?: string | null;
  scanFlagged?: boolean;
  /** Imports only: SHA-256 computed on this Mac at import. */
  sha256?: string | null;
  /** Imports only: "matched" | "mismatched" after a REAL check; absent = not checked. */
  importCheck?: "matched" | "mismatched" | null;
};
export type MeasuredModel = ModelRow & {
  sizeBytes: number | null; fit: Fit;
  /** Verified local runtime metadata, never inferred from the model name. */
  vision?: boolean;
  contextTokens?: number;
  /** Native navigation evidence; full runtime/file checks still happen on load. */
  chatCandidate?: boolean;
};

export type AnswerRecord = {
  recordVersion: number;
  id: string;
  question: string;
  answerSnippet: string;
  answerText: string;
  programName: string;
  savedAt: string;
  sourceChatId: string;
  sourceMessageId: string;
};

export type DeletedItem =
  | { kind: "model"; deletedAt: string; item: ModelRow }
  | { kind: "answer"; deletedAt: string; item: AnswerRecord };

// The ONE download record lives in `lib/bridge.ts` (`Job`, `DlState`) — the
// downloader writes it; the Downloads list and the rail read it.

export type LibraryView = {
  models: MeasuredModel[];
  answers: AnswerRecord[];
  deleted: DeletedItem[];
  usedBytes: number;
  totalBytes: number;
  availableBytes: number;
  machineBytes: number;
  bytesOnDisk: boolean;
};

export type ChatMessage = {
  receipt?: import("../app-basics/AnswerFooter").AnswerReceipt;
  citations?: import("../file-chat/api").Citation[];
  /** Recorded author for assistant turns in conversations that switch models. */
  modelId?: string | null;
  modelName?: string | null;
  id: string;
  role: "user" | "assistant";
  text: string;
  complete: boolean;
  stopped: boolean;
  lengthLimited?: boolean;
};
export type Chat = {
  tug?: boolean;
  localOnly?: boolean;
  id: string;
  modelId: string;
  modelName: string;
  messages: ChatMessage[];
  createdAt: string;
  updatedAt: string;
  generating: boolean;
  systemPrompt?: string | null;
  title?: string | null;
};
export type Session = {
  cleanShutdown: boolean;
  hasRunBefore: boolean;
  lastChatId: string | null;
  activeModelId: string | null;
  firstLoadNarrated: boolean;
};
export type ChatsView = {
  chats: Chat[];
  drafts: Record<string, string>;
  session: Session;
  unexpectedClose: boolean;
  interruptedChatIds: string[];
};

export type Device = "gpu" | "cpu";
export type LoadPhase = "loadingFile" | "streamingExperts" | "warmingUp";

export type EngineEvent =
  | { type: "loadPhase"; modelId: string; phase: LoadPhase }
  | { type: "loadProgress"; modelId: string; fraction: number }
  | { type: "ready"; modelId: string; modelName: string; device: Device; gpuLayers: number; gpuExpected: boolean; loadMs: number }
  | { type: "notAvailable"; modelId: string; reason: string }
  | { type: "loadFailed"; modelId: string; reason: string; oom: boolean }
  | { type: "token"; chatId: string; messageId: string; text: string }
  | { type: "generationSpeed"; chatId: string; messageId: string; tokensPerSec: number }
  | { type: "complete"; finalText?: string; lengthLimited?: boolean; chatId: string; messageId: string; persisted: boolean; tokens: number; firstTokenMs: number | null; historyComplete: boolean; contextFillPct?: number | null; /** Speed profile only: measured answer speed, tokens per second. */ tokensPerSec?: number }
  | { type: "stopped"; chatId: string; messageId: string; persisted: boolean; /** The device guard stopped the answer to keep the computer responsive (plain words). */ guardReason?: string }
  | { type: "crashed"; modelId: string; reason: string; oom: boolean }
  | { type: "memoryPressure"; active: boolean; availableBytes: number; totalBytes: number }
  | { type: "unloaded" };

export type EngineStatus = {
  engine: string;
  contextTokens?: number | null;
  state: "idle" | "loading" | "ready" | "generating" | "notAvailable" | "failed";
  modelId: string | null;
  modelName: string | null;
  device: Device | null;
  gpuExpected: boolean;
};

export type SendInput = {
  editMessageId?: string;
  starterTask?: boolean;
  chatId: string | null;
  modelId: string;
  modelName: string;
  text: string;
  regenerateMessageId: string | null;
  fileJobId?: string;
  /** 0.2.117: @mentions that pick this message's files for retrieval only; the saved message text is unchanged. */
  fileScope?: string;
};

// ------------------------------------------------------------ interface

export interface Api {
  libraryGet(): Promise<LibraryView>;
  libraryImportFile(path: string, name?: string): Promise<LibraryView>;
  libraryRename(id: string, name: string): Promise<LibraryView>;
  libraryDelete(id: string): Promise<LibraryView>;
  libraryPutBack(id: string): Promise<LibraryView>;
  libraryDeleteForever(id: string): Promise<LibraryView>;
  answersSave(input: { question: string; answerText: string; programName: string; sourceChatId: string; sourceMessageId: string }): Promise<AnswerRecord>;
  revealPath(path: string): Promise<void>;
  chatsLaunch(): Promise<ChatsView>;
  chatsGet(): Promise<ChatsView>;
  sessionMarkRelaunchSeen(chatId: string | null): Promise<void>;
  sessionSetActive(p: { modelId?: string; chatId?: string; firstLoadNarrated?: boolean }): Promise<void>;
  chatSend(input: SendInput): Promise<{ chat: Chat; messageId: string; notice?: string | null }>;
  chatDelete(id: string): Promise<Chat | null>;
  chatRestore(chat: Chat): Promise<void>;
  chatNew(input: { modelId: string; modelName: string; tug?: boolean }): Promise<Chat>;
  chatSetSystemPrompt(chatId: string, systemPrompt: string): Promise<Chat>;
  chatSetTitle(chatId: string, title: string): Promise<Chat>;
  chatExport(id: string): Promise<string>;
  draftSet(modelId: string, text: string): Promise<void>;
  engineLoad(modelId: string): Promise<void>;
  engineStop(): Promise<void>;
  engineCancelLoad(): Promise<void>;
  engineUnload(): Promise<void>;
  engineStatus(): Promise<EngineStatus>;
  fitBiggestThatFits(excludeId: string | null): Promise<string | null>;
  onEngineEvent(cb: (e: EngineEvent) => void): Promise<() => void>;
  /** Native drag-drop of files (Tauri) — paths, never contents. */
  onFileDrop(cb: (paths: string[]) => void): Promise<() => void>;
  /** Real reachability read for the switcher's offline line (L-W3-NEW-05). */
  isOnline(): boolean;
}

// --------------------------------------------------------------- tauri

async function inv<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

const tauriApi: Api = {
  libraryGet: () => inv("library_get"),
  libraryImportFile: (path, name) => inv("library_import_file", { path, name: name ?? null }),
  libraryRename: (id, name) => inv("library_rename", { id, name }),
  libraryDelete: (id) => inv("library_delete", { id }),
  libraryPutBack: (id) => inv("library_put_back", { id }),
  libraryDeleteForever: (id) => inv("library_delete_forever", { id }),
  answersSave: (input) => inv("answers_save", { input }),
  revealPath: (path) => inv("reveal_path", { path }),
  chatsLaunch: () => inv("chats_launch"),
  chatsGet: () => inv("chats_get"),
  sessionMarkRelaunchSeen: (chatId) => inv("session_mark_relaunch_seen", { chatId }),
  sessionSetActive: (p) =>
    inv("session_set_active", {
      modelId: p.modelId ?? null,
      chatId: p.chatId ?? null,
      firstLoadNarrated: p.firstLoadNarrated ?? null,
    }),
  chatSend: (input) => inv("chat_send", { input }),
  chatDelete: (id) => inv("chat_delete", { id }),
  chatRestore: (chat) => inv("chat_restore", { chat }),
  chatNew: (input) => inv("chat_new", { input }),
  chatSetSystemPrompt: (chatId, systemPrompt) => inv("chat_set_system_prompt", { chatId, systemPrompt }),
  chatSetTitle: (chatId, title) => inv("chat_set_title", { chatId, title }),
  chatExport: (id) => inv("chat_export", { id }),
  draftSet: (modelId, text) => inv("draft_set", { modelId, text }),
  engineLoad: (modelId) => inv("engine_load", { modelId }),
  engineStop: () => inv("engine_stop"),
  engineCancelLoad: () => inv("engine_cancel_load"),
  engineUnload: () => inv("engine_unload"),
  engineStatus: () => inv("engine_status"),
  fitBiggestThatFits: (excludeId) => inv("fit_biggest_that_fits", { excludeId }),
  onEngineEvent: async (cb) => {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<EngineEvent>("engine://event", (e) => cb(e.payload));
  },
  onFileDrop: async (cb) => {
    const { getCurrentWebview } = await import("@tauri-apps/api/webview");
    return getCurrentWebview().onDragDropEvent((e) => {
      if (e.payload.type === "drop") cb(e.payload.paths);
    });
  },
  isOnline: () => navigator.onLine,
};

// ------------------------------------------------------------- browser
// In-memory, honest. No engine: `engineLoad` emits notAvailable.

type Listener = (e: EngineEvent) => void;

function nowIso(): string {
  return new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
}
let counter = 0;
function newId(): string {
  counter += 1;
  return `${Date.now().toString(16)}-${counter.toString(16)}`;
}
export function snippet140(text: string): string {
  const flat = text.split(/\s+/).filter(Boolean).join(" ");
  if ([...flat].length <= 140) return flat;
  const head = [...flat].slice(0, 140).join("");
  const cut = head.lastIndexOf(" ");
  const base = (cut > 70 ? head.slice(0, cut) : head).replace(/[ ,;:—-]+$/, "");
  return base + "…";
}

class BrowserApi implements Api {
  private lib: { models: ModelRow[]; answers: AnswerRecord[]; deleted: DeletedItem[] } = {
    models: [],
    answers: [],
    deleted: [],
  };
  private chats = new Map<string, Chat>();
  private drafts: Record<string, string> = {};
  private session: Session = { cleanShutdown: false, hasRunBefore: false, lastChatId: null, activeModelId: null, firstLoadNarrated: false };
  private listeners = new Set<Listener>();
  private status: EngineStatus = { engine: "not-wired", state: "idle", modelId: null, modelName: null, device: null, gpuExpected: false };

  /** Review fixtures may seed the in-memory store (dev index only). */
  seed(lib: Partial<typeof this.lib>, chats: Chat[] = []) {
    this.lib = { ...this.lib, ...lib };
    for (const c of chats) this.chats.set(c.id, c);
  }

  private emit(e: EngineEvent) {
    for (const l of this.listeners) l(e);
  }
  private view(): LibraryView {
    // Browser: sizes are unmeasurable (no filesystem) → null, honestly.
    const machineBytes = ((navigator as unknown as { deviceMemory?: number }).deviceMemory ?? 0) * 1024 ** 3;
    return {
      models: this.lib.models.map((m) => ({ ...m, sizeBytes: null, fit: { class: "unknown", needsBytes: null, machineBytes } })),
      answers: this.lib.answers,
      deleted: this.lib.deleted,
      usedBytes: 0,
      totalBytes: 0,
      availableBytes: 0,
      machineBytes,
      bytesOnDisk: false,
    };
  }
  private chatsView(unexpected = false): ChatsView {
    const chats = [...this.chats.values()].sort((a, b) => (a.updatedAt < b.updatedAt ? 1 : -1));
    return {
      chats,
      drafts: this.drafts,
      session: this.session,
      unexpectedClose: unexpected,
      interruptedChatIds: chats.filter((c) => c.generating).map((c) => c.id),
    };
  }

  async libraryGet() {
    return this.view();
  }
  async libraryImportFile(path: string, name?: string) {
    const id = newId();
    const display = name ?? path.split("/").pop()?.replace(/\.gguf$/i, "") ?? "Model";
    this.lib.models.unshift({ id, name: display, path, addedAt: nowIso(), checked: false, appManaged: false, purpose: "" });
    // The unwatched download row is the downloader's (native only): nothing to fake here.
    return this.view();
  }
  async libraryRename(id: string, name: string) {
    const m = this.lib.models.find((x) => x.id === id);
    if (m) m.name = name.trim();
    return this.view();
  }
  async libraryDelete(id: string) {
    const mi = this.lib.models.findIndex((x) => x.id === id);
    if (mi >= 0) {
      const [item] = this.lib.models.splice(mi, 1);
      this.lib.deleted.unshift({ kind: "model", deletedAt: nowIso(), item });
    } else {
      const ai = this.lib.answers.findIndex((x) => x.id === id);
      if (ai >= 0) {
        const [item] = this.lib.answers.splice(ai, 1);
        this.lib.deleted.unshift({ kind: "answer", deletedAt: nowIso(), item });
      }
    }
    return this.view();
  }
  async libraryPutBack(id: string) {
    const di = this.lib.deleted.findIndex((d) => d.item.id === id);
    if (di >= 0) {
      const [d] = this.lib.deleted.splice(di, 1);
      if (d.kind === "model") this.lib.models.unshift(d.item);
      else this.lib.answers.unshift(d.item);
    }
    return this.view();
  }
  async libraryDeleteForever(id: string) {
    this.lib.deleted = this.lib.deleted.filter((d) => d.item.id !== id);
    return this.view();
  }
  async answersSave(input: { question: string; answerText: string; programName: string; sourceChatId: string; sourceMessageId: string }) {
    const existing = this.lib.answers.find((a) => a.sourceChatId === input.sourceChatId && a.sourceMessageId === input.sourceMessageId);
    const rec: AnswerRecord = existing
      ? { ...existing, savedAt: nowIso(), answerSnippet: snippet140(input.answerText), answerText: input.answerText }
      : {
          recordVersion: 1, id: newId(), question: input.question, answerSnippet: snippet140(input.answerText),
          answerText: input.answerText, programName: input.programName, savedAt: nowIso(),
          sourceChatId: input.sourceChatId, sourceMessageId: input.sourceMessageId,
        };
    this.lib.answers = [rec, ...this.lib.answers.filter((a) => a.id !== rec.id)];
    return rec;
  }
  async revealPath() {}
  async chatsLaunch() {
    const unexpected = this.session.hasRunBefore && !this.session.cleanShutdown;
    this.session.hasRunBefore = true;
    this.session.cleanShutdown = false;
    return this.chatsView(unexpected);
  }
  async chatsGet() {
    return this.chatsView();
  }
  async sessionMarkRelaunchSeen(chatId: string | null) {
    const c = chatId ? this.chats.get(chatId) : undefined;
    if (c) c.generating = false;
  }
  async sessionSetActive(p: { modelId?: string; chatId?: string; firstLoadNarrated?: boolean }) {
    if (p.modelId !== undefined) this.session.activeModelId = p.modelId;
    if (p.chatId !== undefined) this.session.lastChatId = p.chatId;
    if (p.firstLoadNarrated !== undefined) this.session.firstLoadNarrated = p.firstLoadNarrated;
  }
  async chatSend(): Promise<{ chat: Chat; messageId: string; notice?: string | null }> {
    // No engine in the browser: this is the honest refusal, never a fake answer.
    throw new Error("no_model_running");
  }
  async chatDelete(id: string) {
    const c = this.chats.get(id) ?? null;
    this.chats.delete(id);
    return c;
  }
  async chatRestore(chat: Chat) {
    this.chats.set(chat.id, chat);
  }
  async chatNew(input: { modelId: string; modelName: string; tug?: boolean }) {
    const chat: Chat = {
      id: newId(),
      ...(input.tug ? { tug: true } : {}),
      modelId: input.modelId,
      modelName: input.modelName,
      messages: [],
      createdAt: nowIso(),
      updatedAt: nowIso(),
      generating: false,
      systemPrompt: null,
      title: null,
    };
    this.chats.set(chat.id, chat);
    return chat;
  }
  async chatSetTitle(chatId: string, title: string) {
    const c = this.chats.get(chatId);
    if (!c) throw new Error("chat not found");
    const trimmed = title.trim();
    const next = { ...c, title: trimmed ? trimmed : null, updatedAt: nowIso() };
    this.chats.set(chatId, next);
    return next;
  }
  async chatSetSystemPrompt(chatId: string, systemPrompt: string) {
    const c = this.chats.get(chatId);
    if (!c) throw new Error("chat not found");
    const trimmed = systemPrompt.trim();
    const next = { ...c, systemPrompt: trimmed ? trimmed : null, updatedAt: nowIso() };
    this.chats.set(chatId, next);
    return next;
  }
  async chatExport(id: string) {
    const c = this.chats.get(id);
    if (!c) throw new Error("chat not found");
    return JSON.stringify(c, null, 2);
  }
  async draftSet(modelId: string, text: string) {
    if (text) this.drafts[modelId] = text;
    else delete this.drafts[modelId];
  }
  async engineLoad(modelId: string) {
    this.status = { ...this.status, state: "notAvailable", modelId };
    queueMicrotask(() => this.emit({ type: "notAvailable", modelId, reason: "engine not available in this build" }));
  }
  async engineStop() {}
  async engineCancelLoad() {}
  async engineUnload() {
    this.status = { ...this.status, state: "idle", modelId: null, modelName: null };
    this.emit({ type: "unloaded" });
  }
  async engineStatus() {
    return this.status;
  }
  async fitBiggestThatFits() {
    return null; // sizes unmeasurable in the browser → no {fits} claim
  }
  async onEngineEvent(cb: Listener) {
    this.listeners.add(cb);
    return () => {
      this.listeners.delete(cb);
    };
  }
  async onFileDrop() {
    return () => {};
  }
  isOnline() {
    return navigator.onLine;
  }
}

export const browserApi = new BrowserApi();
export const api: Api = isTauri ? tauriApi : browserApi;

// -------------------------------------------------------------- format

/** Sizes people read: "397 MB", "4.2 GB". Measured bytes in, never invented — decimal (MB-UNIT-SITEWIDE), one formatter: `fmtGb`. */
export function formatBytes(bytes: number): string {
  return fmtGb(bytes);
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** "Sep 12" for row dates. */
export function formatDate(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  return `${MONTHS[d.getMonth()]} ${d.getDate()}`;
}

/** "just now" (< 60 s) or "Sep 24, 9:41 PM" for answer cards. */
export function formatSavedAt(iso: string, now: number = Date.now()): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  if (now - d.getTime() < 60_000) return "just now";
  let h = d.getHours();
  const ampm = h >= 12 ? "PM" : "AM";
  h = h % 12 || 12;
  const m = d.getMinutes().toString().padStart(2, "0");
  return `${MONTHS[d.getMonth()]} ${d.getDate()}, ${h}:${m} ${ampm}`;
}

/** Earned ETA text: "2 minutes", "40 seconds" — only from a measured value. */
export function formatEta(seconds: number): string {
  if (seconds < 60) return `${Math.max(1, Math.round(seconds))} seconds`;
  const m = Math.round(seconds / 60);
  return m === 1 ? "1 minute" : `${m} minutes`;
}
