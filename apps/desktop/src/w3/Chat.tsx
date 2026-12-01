import { containsSecret, redactSecrets, SECRET_NOTICE } from "../conductor/guard";
import { deleteNativeWidgetState, restoreNativeWidgetState } from '../just-ask/widgets/native-history';
import { friendlyModelName } from "../lib/friendly-name";
import { saveChatReceipt } from "../app-basics/chat-receipts";
import { continuationRequest, PRESSURE_MIN_MODEL_BYTES } from './chatMachine';
import { FocusedDialog } from '../a11y/FocusedDialog';
import { uxPolishOn } from "../ux-polish/flag";
import { hasSharedHandoff, takeSharedHandoff } from '../cluster/confirmed-handoff';
/**
 * W3 chat surface (F6). Renders F8's states VERBATIM from `chatMachine.ts`:
 * no reword, no reorder, no added CTAs, one primary action per state, the
 * indicator always visible, input gated by engine state.
 *
 * Frames: flows/w3-run-chat-switching/frames/w01…w26 + Cycle A/B/C
 * supersessions (ca1, ca3a, ca3b, ca5b, cb2, cc1).
 */
import { useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";
import { useCommittedCallback } from "../lib/use-committed-callback";
import { createChatDraftWriter } from "./chat-draft-writer";
import { ChatMessageRow } from "./chat-threads/ChatMessageRow";
import { api, formatBytes, type AnswerRecord, type EngineEvent, type Chat as ChatT, type ChatMessage, type MeasuredModel } from "../lib/api";
import { LargerModelCard } from "../home/LargerModelCard";
import { localRequestNeedsLargerModel } from "../home/model-capability";
import { W3 } from "../lib/locks-w3w4";
import { applyMachineSlot } from "../lib/strings";
import { ZeroMeter } from './ZeroMeter';
import { ClusterSetupProgress, ClusterStartConfirmation, useCluster } from "../cluster/ClusterSettings";
import { clusterApi, type ClusterSetup, type ClusterView } from "../cluster/native";
import { clusterProtoBuildEnabled } from "../cluster/clusterProto";
import { needsClusterSetup } from "../cluster/setup";
import { isTauri } from "../lib/tauri";
import { splitReasoning } from "./reasoning";
import { resumeChatEngine } from "./resumeChatEngine";
import { cpuFasterThanGpu, deviceLine } from "./backendNote";
import {
  chatAnsweredByModel,
  composerEnabled,
  contextRow,
  earnedEtaSeconds,
  genNarration,
  initialState,
  loadSlipped,
  loadStalled,
  promptFor,
  queuedSendDue,
  reduce,
  switcherRows,
  type Action,
  type ChatState,
} from "./chatMachine";
import { ChatQuickPresets } from "./chat-threads/ChatQuickPresets";
import { chatToMarkdown, exportFilename, saveChatExport, type ChatExportResult } from "./chat-threads/exportChat";
import { ChatExportNotice } from "./chat-threads/ChatExportNotice";
import { PromptPresets } from "./chat-threads/PromptPresets";
import { useFeatures024 } from "../lib/desktop024";
import { SystemPromptEditor } from "./chat-threads/SystemPromptEditor";
import { ThreadHeader, headerTokensPerSec } from "./chat-threads/ThreadHeader";
import { ThreadSidebar } from "./chat-threads/ThreadSidebar";
import { insertPastedText, transferFiles } from "../file-chat/composer-paste";
import { VirtualizedTranscript } from "./chat-threads/VirtualizedTranscript";
import { preserveRecoveryPrompt, requestRecommendedChat, takeRecoveredPrompt } from "../lib/chat-recovery";

import { AttachmentMenu, FilePanel } from "../file-chat/FilePanel";
import { SourceReader } from "../file-chat/SourceReader";
import { useFiles, type FileState } from "../file-chat/useFiles";
import { fileApi, type Citation, type SourcePage } from "../file-chat/api";
import { ContextBudget } from "../file-chat/ContextBudget";
import { launchThread } from "./launch-thread";
import { CommunityStarCard, launchLinks } from "../community/CommunityLinks";
import { claimStarCard } from "../community/engagement.mjs";
import { composerCommand, filesForSend, insertFileMention, mentionedFiles, mentionSuggestions, referencedFiles, scopeMentions } from "./composerActions";
import { nearTranscriptTail, transcriptFollowTop } from "./transcript-follow";

// Route changes unmount Chat. Keep native writes ordered across that lifetime.
const liveDraftWriter = createChatDraftWriter((id, text) => api.draftSet(id, redactSecrets(text)));
if (typeof window !== "undefined") window.addEventListener("pagehide", () => { void liveDraftWriter.flush().catch(() => {}); });

const GIB = 1024 ** 3;
// A stalled native command must offer recovery instead of waiting forever.
// Measured from the latest real load progress, not the click: a model split
// across computers streams gigabytes over the local link for minutes while
// still reporting progress. A start that reports nothing is still bounded.
const START_TIMEOUT_MS = 120_000;

function explicitlyRequestsSplit(view: ClusterView | null, modelId: string): boolean {
  return needsClusterSetup(view, {id: modelId, sizeBytes: null}) &&
    !(view?.topology?.state === "running" && view.topology.model === view.setup?.model);
}

/** 0.2.117 (#6 review r1): per Library chat, which files were already sent and which files each scoped turn was for. */
const LIBRARY_FILES_KEY = (chatId: string) => `hb:library:chat-files:${chatId}`;
function readLibraryFiles(chatId: string): { sent: Set<string>; turns: Record<string, string[]> } {
  try {
    const v = JSON.parse(localStorage.getItem(LIBRARY_FILES_KEY(chatId)) || "{}");
    const ids = (x: unknown) => Array.isArray(x) ? x.filter((i): i is string => typeof i === "string") : [];
    const turns: Record<string, string[]> = {};
    if (v && typeof v.turns === "object") for (const [k, x] of Object.entries(v.turns as Record<string, unknown>)) turns[k] = ids(x);
    return { sent: new Set(ids(v?.sent)), turns };
  } catch { return { sent: new Set(), turns: {} }; }
}
function forgetLibraryFiles(chatId: string) { try { localStorage.removeItem(LIBRARY_FILES_KEY(chatId)); } catch { /* private window */ } }
function saveLibraryFiles(chatId: string, sent: Set<string>, turnMessageIds: string[], turnFiles: string[] | null) {
  try {
    const turns = readLibraryFiles(chatId).turns;
    for (const id of turnMessageIds) { if (turnFiles) turns[id] = turnFiles; else delete turns[id]; }
    const kept = Object.fromEntries(Object.entries(turns).slice(-200));
    localStorage.setItem(LIBRARY_FILES_KEY(chatId), JSON.stringify({ sent: [...sent].slice(-200), turns: kept }));
  } catch { /* private window: this window still remembers */ }
}

export type ChatFixture = {
  state: ChatState;
  files?: FileState;
  sourcePage?: SourcePage;
  fitsName?: string | null;
  offline?: boolean;
  /** Review-only thread list when `chatThreadsEnabled` is on. */
  threadCatalog?: ChatT[];
  /** Files already sent per chat id (review fixtures). */
  sentFileIds?: Record<string, string[]>;
};

export function Chat({
  models: libraryModels,
  os,
  onDiscover,
  onLibrary,
  requestedModelId,
  fixture,
  reviewTag,
  chatThreadsEnabled = false,
  chatWithFilesEnabled = false,
  onRequestedModelDone,
}: {
  models: MeasuredModel[];
  os: string;
  onDiscover: () => void;
  onLibrary: () => void;
  /** `Chat` pressed on a Library row: load this model now. */
  requestedModelId?: string | null;
  fixture?: ChatFixture;
  reviewTag?: string;
  /** Settings: desktop chat threads (sidebar, export, system prompt). Default off. */
  chatThreadsEnabled?: boolean;
  chatWithFilesEnabled?: boolean;
  /** The person picked another model in the chat: the Library request is used up. */
  onRequestedModelDone?: () => void;
}) {
  const [localModels, setLocalModels] = useState<MeasuredModel[]>([]);
  const [localModelsNotice, setLocalModelsNotice] = useState<string | null>(null);
  const models = useMemo(() => {
    const ids = new Set(libraryModels.map(model => model.id));
    return [...libraryModels, ...localModels.filter(model => !ids.has(model.id))];
  }, [libraryModels, localModels]);
  const refreshLocalModels = useCallback(async () => {
    if (!isTauri || fixture) return;
    try { setLocalModels(await fileApi.localModels()); setLocalModelsNotice(null); }
    catch { setLocalModelsNotice("Start Ollama locally to use its downloaded models. Image chat needs a vision model, such as Gemma 3 4B."); }
  }, [fixture]);
  useEffect(() => { void refreshLocalModels(); }, [refreshLocalModels]);
  const [live, dispatchLive] = useReducer(reduce, undefined, () => initialState(Date.now()));
  const s = fixture ? fixture.state : live;
  const { view: clusterView } = useCluster();
  const [clusterStart, setClusterStart] = useState<{ model: { id: string; name: string }; resume: boolean; setup: ClusterSetup | null; error: string | null; preparing?: boolean } | null>(null);
  const features024 = useFeatures024();
  const [excludedClusterPeers, setExcludedClusterPeers] = useState<string[]>([]);
  const setupAttempt = useRef(0);
  const filePreparation = useRef<number | null>(null);
  useEffect(() => () => {
    setupAttempt.current++;
    // Navigation invalidates auto-start. A newer native preparation cancels
    // previous work; a global cancel here could revoke that newer request.
    filePreparation.current = null;
  }, []);
  const runsAcrossMacs = s.engine.kind === "ready" && clusterView?.enabled === true && clusterView.topology?.state === "running";
  const dispatch = useCallback((a: Action) => (fixture ? undefined : dispatchLive(a)), [fixture]);
  const [fitsLive, setFitsName] = useState<string | null>(null);
  const fitsName = fixture ? fixture.fitsName ?? null : fitsLive;
  const [pillOpen, setPillOpen] = useState(false);
  const [whatOpen, setWhatOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const fixtureMode = !!fixture;
  const draftWriter = useMemo(() => fixtureMode ? createChatDraftWriter((id, text) => api.draftSet(id, redactSecrets(text))) : liveDraftWriter, [fixtureMode]);
  const persistDraft = useCallback((id: string, text: string) => draftWriter.persist(id, text), [draftWriter]);
  useEffect(() => {
    const flush = () => { void draftWriter.flush().catch(() => {}); };
    const hidden = () => { if (document.visibilityState === "hidden") flush(); };
    window.addEventListener("pagehide", flush);
    document.addEventListener("visibilitychange", hidden);
    return () => { flush(); window.removeEventListener("pagehide", flush); document.removeEventListener("visibilitychange", hidden); };
  }, [draftWriter]);
  const [loadNotice, setLoadNotice] = useState<string | null>(null);
  const [sendError, setSendError] = useState<string | null>(null);
  const [heldRequest, setHeldRequest] = useState<{ modelId: string; chatId?: string } | null>(null);
  const [composerNotice, setComposerNotice] = useState<string | ChatExportResult | null>(null);
  const [systemEditOpen, setSystemEditOpen] = useState(false);
  const [systemDraft, setSystemDraft] = useState("");
  const [mentionIndex, setMentionIndex] = useState(0);
  const [editingMessageId, setEditingMessageId] = useState<string | null>(null);
  const [sendPending, setSendPending] = useState(false);
  const [threadSwitching, setThreadSwitching] = useState(false);
  const [requireModelSelection, setRequireModelSelection] = useState(false);
  const threadSwitchingRef = useRef(false);
  const [openSource, setOpenSource] = useState<Citation | null>(null);
  const [draggingFiles, setDraggingFiles] = useState(false);
  const sendingRef = useRef(false);
  const pendingSendEventsRef = useRef<EngineEvent[]>([]);
  const creatingChat = useRef<Promise<ChatT> | null>(null);
  const [thinkingOpen, setThinkingOpen] = useState<Record<string, boolean>>({});
  const [launchReady, setLaunchReady] = useState(false);
  const [onlineLive, setOnline] = useState<boolean>(api.isOnline());
  const online = fixture ? !fixture.offline : onlineLive;
  const draftsRef = useRef<Record<string, string>>({});
  const recoveredRetryRef = useRef<{chatId: string; messageId: string; prompt: string} | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const pastedCaret = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (pastedCaret.current === null) return;
    inputRef.current?.setSelectionRange(pastedCaret.current, pastedCaret.current);
    pastedCaret.current = null;
  }, [draft]);
  /** The model a load was asked for and has not answered yet (one load per ask). */
  const loadAskedRef = useRef<string | null>(null);
  const cancelledModelRef = useRef<string | null>(null);
  const engineSubscribedRef = useRef(false);
  const requestedModelRef = useRef(requestedModelId);
  requestedModelRef.current = requestedModelId;
  // A Library request the person replaced by picking another model in the chat.
  // It must never load the old model back (a re-render or a models refresh is not a new request).
  const supersededRequestRef = useRef<string | null>(null);
  useEffect(() => { if (!requestedModelId) supersededRequestRef.current = null; }, [requestedModelId]);
  /** The Library request is one-shot: once acted on (or replaced), no re-render or remount applies it again. */
  const consumeRequest = () => {
    const id = requestedModelRef.current;
    if (!id || supersededRequestRef.current === id) return;
    supersededRequestRef.current = id;
    onRequestedModelDone?.();
  };
  const threadRef = useRef<HTMLDivElement | null>(null);
  const followTranscriptRef = useRef(true);
  const transcriptTailId = useRef<string | null>(null);
  transcriptTailId.current = s.chat?.messages[s.chat.messages.length - 1]?.id ?? null;
  const [threadScrollEl, setThreadScrollEl] = useState<HTMLElement | null>(null);
  const bindThreadRoot = useCallback((el: HTMLDivElement | null) => { threadRef.current = el; setThreadScrollEl(el); }, []);
  useEffect(() => { for (const message of s.chat?.messages || []) if (message.receipt) saveChatReceipt(message.id, message.receipt); }, [s.chat?.messages]);
  const [threadCatalog, setThreadCatalog] = useState<ChatT[]>(fixture?.threadCatalog ?? []);
  const threadReadRevision = useRef(0);
  const [modelSwitchNote, setModelSwitchNote] = useState<{ fromModel: string; toModel: string } | null>(null);
  const [presetNotice, setPresetNotice] = useState<string | null>(null);
  const slot = (t: string) => applyMachineSlot(t, os);
  // Measured backend choice: a CPU that beat the GPU here is labelled as such.
  const [cpuFaster, setCpuFaster] = useState(false);
  const readyOnCpu = s.engine.kind === "ready" && s.engine.device === "cpu" ? s.engine.modelId : null;
  useEffect(() => {
    if (!readyOnCpu || fixture) { setCpuFaster(false); return; }
    let alive = true;
    void cpuFasterThanGpu().then((v) => { if (alive) setCpuFaster(v); });
    return () => { alive = false; };
  }, [readyOnCpu, fixture]);

  const refreshThreads = useCallback(() => {
    if (!chatThreadsEnabled || fixture) return;
    const revision = ++threadReadRevision.current;
    void api.chatsGet().then((v) => { if (threadReadRevision.current === revision) setThreadCatalog(v.chats); }).catch(() => {});
  }, [chatThreadsEnabled, fixture]);
  useEffect(() => {
    if (!s.gen) refreshThreads();
  }, [s.gen?.messageId, refreshThreads]);

  const modelById = (id: string | null | undefined) => models.find((m) => m.id === id) ?? null;
  const currentModel = s.engine.kind === "ready" || s.engine.kind === "loading" || s.engine.kind === "crashed" || s.engine.kind === "loadFailed"
    ? { id: s.engine.modelId, name: s.engine.modelName }
    : null;
  const selectedModel = modelById(currentModel?.id);

  const activeChatId = useRef(s.chat?.id ?? null); activeChatId.current = s.chat?.id ?? null;
  const activeModelId = useRef(currentModel?.id ?? null); activeModelId.current = currentModel?.id ?? null;

  async function ensureFileChat(): Promise<string> {
    if (s.chat) return s.chat.id;
    if (!currentModel) throw new Error("Load a chat model before adding files.");
    creatingChat.current ??= api.chatNew({ modelId: currentModel.id, modelName: currentModel.name });
    try { const chat = await creatingChat.current; dispatch({ type: "chatLoaded", chat }); refreshThreads(); return chat.id; }
    finally { creatingChat.current = null; }
  }
  const files = useFiles({ enabled: chatWithFilesEnabled, chatId: s.chat?.id ?? null, ensureChat: ensureFileChat,
    disabled: !currentModel || !!s.gen || sendPending || threadSwitching || !!clusterStart || runsAcrossMacs, fixture: fixture?.files });
  // 0.2.117 (external review #6, Library model chat): files stay attached to a chat, and every later message used to
  // search all of them. Same rule as Tug's composer: without an @mention, a message is for the files attached since
  // the last send; with none new, follow-ups keep every file. Saved per chat (it survives a page change or relaunch).
  const sentFileIds = useRef(new Map<string, Set<string>>(Object.entries(fixture?.sentFileIds ?? {}).map(([id, ids]) => [id, new Set(ids)])));
  const sentFilesFor = (id: string | null | undefined) => {
    if (!id) return new Set<string>();
    let ids = sentFileIds.current.get(id);
    if (!ids) { ids = readLibraryFiles(id).sent; sentFileIds.current.set(id, ids); }
    return ids;
  };
  const sentFiles = sentFilesFor(s.chat?.id);
  useEffect(() => { setOpenSource(null); setSendError(null); setEditingMessageId(null); }, [s.chat?.id]);

  // ---- launch: session, relaunch detection, last thread, engine events ----
  useEffect(() => {
    if (fixture) return;
    let un: (() => void) | undefined;
    let alive = true;
    let engineRevision = 0;
    (async () => {
      await draftWriter.flush();
      if (!alive) return;
      const cv = await api.chatsLaunch();
      if (!alive) return;
      draftsRef.current = cv.drafts;
      const lastId = cv.session.lastChatId;
      const last = cv.chats.find((c) => c.id === lastId) ?? null;
      const interruptedChat = cv.interruptedChatIds.length ? cv.chats.find((c) => c.id === cv.interruptedChatIds[0]) ?? null : null;
      setThreadCatalog(cv.chats);
      dispatch({ type: "chatLoaded", chat: launchThread({ last, interrupted: interruptedChat, requestedModelId: requestedModelRef.current }) });
      dispatch({
        type: "relaunch",
        unexpectedClose: cv.unexpectedClose,
        interrupted: interruptedChat ? { chatId: interruptedChat.id, modelName: interruptedChat.modelName } : null,
        firstLoadNarrated: cv.session.firstLoadNarrated,
      });
      if (interruptedChat) await api.sessionMarkRelaunchSeen(interruptedChat.id);
      un = await api.onEngineEvent((e) => {
        if ('modelId' in e && e.modelId === cancelledModelRef.current) return;
        // A snapshot in flight must not overwrite a newer engine transition.
        // Memory pressure is independent and is preserved by restoration.
        if (e.type !== "memoryPressure") engineRevision++;
        // The asked-for load has answered (or the engine went away): a later
        // ask for the same model is a real new load.
        if (e.type !== "loadPhase" && e.type !== "loadProgress") loadAskedRef.current = null;
        // Native inference can emit before async chatSend returns its ids.
        // Replay those events only after the matching sendStarted snapshot.
        if (sendingRef.current && (['token', 'complete', 'stopped'].includes(e.type) || e.type === 'crashed' && e.modelId === activeModelId.current)) {
          pendingSendEventsRef.current.push(e);
          return;
        }
        dispatch({ type: "engine", event: e, now: Date.now() });
      });
      if (!alive) { un(); return; }
      engineSubscribedRef.current = true;
      // Resume the model that was active — W16 "everything's as you left it".
      const active = cv.session.activeModelId;
      const revision = engineRevision;
      await resumeChatEngine({
        readStatus: () => api.engineStatus(),
        currentModel: () => {
          // A load already asked during launch (the Library request) wins over the last active model.
          const asked = requestedModelRef.current ?? loadAskedRef.current;
          const wanted = asked ?? active;
          return asked || !interruptedChat ? models.find((x) => x.id === wanted) ?? null : null;
        },
        isCurrent: () => alive && engineRevision === revision,
        shouldReload: async model => clusterProtoBuildEnabled() && isTauri &&
          (hasSharedHandoff(model.id) || explicitlyRequestsSplit(await clusterApi.view().catch(() => null), model.id)),
        restoreReady: (model, device, gpuExpected) => dispatch({ type: "engineRestored", model, device, gpuExpected, now: Date.now() }),
        load: (model) => startLoad(model, false, true),
      });
      if (alive) setLaunchReady(true);
    })();
    const onl = () => setOnline(api.isOnline());
    window.addEventListener("online", onl);
    window.addEventListener("offline", onl);
    return () => {
      alive = false;
      engineSubscribedRef.current = false;
      un?.();
      window.removeEventListener("online", onl);
      window.removeEventListener("offline", onl);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fixture]);

  // Library `Chat` on a row while already mounted.
  useEffect(() => {
    if (fixture || !requestedModelId || !engineSubscribedRef.current || supersededRequestRef.current === requestedModelId) return;
    const m = modelById(requestedModelId);
    if (!m || s.engine.kind === "loading") return;
    // Launch restoration already attempted this model. Keep its failure visible
    // until an explicit retry; launchReady/model refresh is not another request.
    if (s.engine.kind === "loadFailed" && s.engine.modelId === m.id) return;
    if (s.engine.kind === "ready" && s.engine.modelId === m.id) {
      if (!clusterProtoBuildEnabled() || !isTauri) { consumeRequest(); return; }
      let current = true;
      const attempt = setupAttempt.current;
      void clusterApi.view().then(fresh => {
        if (!current || requestedModelRef.current !== m.id || setupAttempt.current !== attempt) return;
        if (hasSharedHandoff(m.id) || explicitlyRequestsSplit(fresh, m.id)) void startLoad(m, false);
        else consumeRequest();
      }).catch(() => {});
      return () => { current = false; };
    }
    void startLoad(m, false);
    // Recheck once the library row and engine subscription arrive; the
    // download may finish before either is available on the chat screen.
    // Re-check when the engine settles: a request that waited for another load runs after it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [requestedModelId, models, launchReady, s.engine.kind]);

  useEffect(() => {
    if (fixture || !launchReady || s.engine.kind !== "idle" || !s.chat?.modelId.startsWith("ollama:")) return;
    const model = localModels.find(m => m.id === s.chat?.modelId);
    if (model) void startLoad(model, false, true);
    // Restore after the local runtime's models arrive, without restarting failed loads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [localModels, launchReady, s.engine.kind, s.chat?.id]);

  // ---- the real clock -----------------------------------------------------
  useEffect(() => {
    if (fixture) return;
    const id = window.setInterval(() => dispatch({ type: "tick", now: Date.now() }), 1000);
    return () => window.clearInterval(id);
  }, [fixture, dispatch]);

  // ---- W24 silent draft restore on ready --------------------------------
  useEffect(() => {
    if (fixture) return;
    if (s.engine.kind === "ready") {
      const recovered = takeRecoveredPrompt();
      const d = recovered ?? draftsRef.current[s.engine.modelId] ?? "";
      setDraft(d);
      if (recovered) {
        draftsRef.current[s.engine.modelId] = recovered;
        void persistDraft(s.engine.modelId, recovered).catch(() => {});
        const messages = (s.chat?.messages ?? []).map(m => m.role === "assistant" && !m.modelName && m.modelId === s.chat?.modelId ? { ...m, modelName: s.chat?.modelName } : m);
        const answer = messages[messages.length - 1];
        const question = messages[messages.length - 2];
        recoveredRetryRef.current = s.chat && answer?.role === 'assistant' && !answer.complete && question?.role === 'user' && question.text === recovered
          ? {chatId: s.chat.id, messageId: answer.id, prompt: recovered} : null;
      }
      inputRef.current?.focus();
      void api.sessionSetActive({ modelId: s.engine.modelId, firstLoadNarrated: true });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.engine.kind === "ready" ? s.engine.modelId : null]);

  useEffect(() => {
    if (fixture || s.engine.kind !== 'loading' || s.now - (s.engine.lastProgressAt ?? s.engine.startedAt) < START_TIMEOUT_MS) return;
    const { modelId } = s.engine;
    setupAttempt.current++;
    loadAskedRef.current = null;
    cancelledModelRef.current = modelId;
    dispatch({type: 'engine', now: Date.now(), event: {type: 'loadFailed', modelId, oom: false,
      reason: 'The model did not finish starting. Try again or choose the recommended Qwen model.'}});
    void api.engineCancelLoad().catch(() => {});
  }, [fixture, s.engine, s.now, dispatch]);

  useEffect(() => {
    if (fixture || !clusterProtoBuildEnabled() || !isTauri) return;
    const notice = clusterView?.notice;
    if (!notice || s.engine.kind !== "loading") return;
    const model = currentModel;
    if (!model) return;
    loadAskedRef.current = null;
    void api.engineCancelLoad().catch(() => {});
    dispatch({ type: "engine", now: Date.now(), event: { type: "loadFailed", modelId: model.id, reason: notice, oom: false } });
    setClusterStart({ model, resume: false, setup: null, error: notice });
  }, [clusterView?.notice, s.engine.kind, fixture, currentModel?.id, dispatch]);

  // ---- {fits} for the OOM card (live, excludes the failed one)
  useEffect(() => {
    if (fixture) return;
    const wants = (s.engine.kind === "crashed" && s.engine.oom) || s.fitFail;
    if (!wants) return;
    const exclude = s.engine.kind === "crashed" ? s.engine.modelId : currentModel?.id ?? null;
    api.fitBiggestThatFits(exclude).then((id) => setFitsName(modelById(id)?.name ?? null)).catch(() => setFitsName(null));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s.engine.kind, s.fitFail]);

  const transcriptTail =
    s.chat?.messages.length ? s.chat.messages[s.chat.messages.length - 1]?.text.length ?? 0 : 0;

  useLayoutEffect(() => { followTranscriptRef.current = true; }, [s.chat?.id]);

  // Follow tokens and the answer text while near the latest message.
  // Scrolling up must not be undone by the next render.
  useLayoutEffect(() => {
    const el = threadRef.current;
    if (el && followTranscriptRef.current) el.scrollTop = transcriptFollowTop(el, transcriptTailId.current);
  }, [s.chat?.id, s.chat?.messages, transcriptTail, s.gen?.tokens, s.gen?.messageId, s.engine.kind]);

  // Composer, attachment and memory notices can shrink the transcript after a
  // reply completes. Follow that layout change too, while respecting scrollback.
  useLayoutEffect(() => {
    if (!threadScrollEl || typeof ResizeObserver === "undefined") return;
    const follow = () => {
      if (followTranscriptRef.current) threadScrollEl.scrollTop = transcriptFollowTop(threadScrollEl, transcriptTailId.current);
    };
    const observer = new ResizeObserver(follow);
    observer.observe(threadScrollEl);
    const content = threadScrollEl.querySelector(".thread-inner");
    if (content) observer.observe(content);
    return () => observer.disconnect();
  }, [threadScrollEl]);

  useEffect(() => {
    if (!chatThreadsEnabled || fixture || !s.gen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('[role="dialog"], [aria-modal="true"]') || s.switcherOpen || openSource || e.key !== "Escape" || e.metaKey || e.ctrlKey || e.altKey) return;
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      e.preventDefault();
      void api.engineStop();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [chatThreadsEnabled, fixture, s.gen, s.switcherOpen, openSource]);

  // ---- effects behind actions ------------------------------------------
  /** `auto`: a load nobody clicked (launch resume, local runtime restore). */
  async function startLoad(m: { id: string; name: string }, resume: boolean, auto = false) {
    // Loading the requested model, or any model the person chose (a thread, "Use X instead",
    // recovery, retry), uses up the Library request. An automatic load of another model does not.
    if (!auto || m.id === requestedModelRef.current) consumeRequest();
    // Mount can ask twice for the same model (the Library `Chat` tap AND the
    // resume of the active model). Two queued loads meant the first Ready
    // enabled the composer while the second load had the engine unloaded
    // again — the first message was refused (P1-15). One ask per model.
    if (loadAskedRef.current === m.id) return;
    loadAskedRef.current = m.id;
    cancelledModelRef.current = null;
    setLoadNotice(null);
    const attempt = ++setupAttempt.current;
    filePreparation.current = null;
    setClusterStart(null);
    const confirmedShared = takeSharedHandoff(m.id);
    if (confirmedShared && clusterProtoBuildEnabled() && isTauri) {
      filePreparation.current = attempt;
      setClusterStart({model: m, resume, setup: null, error: null, preparing: true});
      try {
        const prepared = await clusterApi.prepareModel(m.id, true, excludedClusterPeers);
        if (attempt !== setupAttempt.current || filePreparation.current !== attempt) return;
        if (prepared.setup?.modelId !== m.id || prepared.setup.phase !== "ready") throw new Error("The other computer is not ready. Check the connection and try again.");
        filePreparation.current = null;
        setClusterStart(null);
        launchEngine(m, resume);
      } catch (e) {
        if (attempt !== setupAttempt.current || filePreparation.current !== attempt) return;
        filePreparation.current = null;
        loadAskedRef.current = null;
        setClusterStart({model: m, resume, setup: null, preparing: false, error: e instanceof Error ? e.message : String(e)});
      }
      return;
    }
    if (clusterProtoBuildEnabled() && isTauri && !m.id.startsWith("ollama:")) {
      try {
        const fresh = await clusterApi.view();
        if (attempt !== setupAttempt.current) return;
        if (needsClusterSetup(fresh, modelById(m.id))) {
          setClusterStart({model: m, resume, setup: null, error: null});
          const prepared = fresh.setup?.modelId === m.id && fresh.setup.phase === "ready"
            ? fresh
            : await clusterApi.prepareModel(m.id, false, excludedClusterPeers);
          if (attempt !== setupAttempt.current) return;
          if (prepared.setup?.modelId !== m.id || prepared.setup.phase !== "ready") throw new Error("The other computer is not ready. Check the connection and try again.");
          setClusterStart({model: m, resume, setup: prepared.setup, error: null});
          return;
        }
      } catch (e) {
        if (attempt !== setupAttempt.current) return;
        loadAskedRef.current = null;
        setClusterStart({model: m, resume, setup: null, error: e instanceof Error ? e.message : String(e)});
        return;
      }
    }
    if (attempt !== setupAttempt.current) return;
    setClusterStart(null);
    launchEngine(m, resume);
  }

  async function prepareAndStartCluster() {
    if (!clusterStart || clusterStart.preparing || filePreparation.current !== null) return;
    const pending = clusterStart;
    const attempt = ++setupAttempt.current;
    filePreparation.current = attempt;
    setClusterStart({...pending, setup: null, error: null, preparing: true});
    try {
      // File retrieval and SHA-256 checks are a visible preparation stage.
      // The engine's load clock starts only after native preparation finishes.
      const prepared = await clusterApi.prepareModel(pending.model.id, true, excludedClusterPeers);
      if (attempt !== setupAttempt.current || filePreparation.current !== attempt) return;
      if (prepared.setup?.modelId !== pending.model.id || prepared.setup.phase !== "ready") throw new Error("The other computer is not ready. Check the connection and try again.");
      filePreparation.current = null;
      setClusterStart(null);
      launchEngine(pending.model, pending.resume);
    } catch (e) {
      if (attempt !== setupAttempt.current || filePreparation.current !== attempt) return;
      filePreparation.current = null;
      loadAskedRef.current = null;
      setClusterStart({...pending, setup: null, preparing: false, error: e instanceof Error ? e.message : String(e)});
    }
  }

  async function cancelClusterSetup() {
    const preparing = filePreparation.current !== null;
    const attempt = ++setupAttempt.current; filePreparation.current = null; loadAskedRef.current = null;
    setClusterStart(null);
    if (preparing) await api.engineCancelLoad().catch(() => {});
    if (attempt === setupAttempt.current) onLibrary();
  }

  function launchEngine(m: { id: string; name: string }, resume: boolean) {
    const attempt = setupAttempt.current;
    dispatch({ type: "loadStarted", model: m, now: Date.now(), resume });
    // engine_load plans from the Library row's own file (no webview path).
    api.engineLoad(m.id).catch((error) => {
      if (attempt !== setupAttempt.current) return;
      loadAskedRef.current = null;
      dispatch({ type: 'engine', now: Date.now(), event: { type: 'loadFailed', modelId: m.id,
        reason: error instanceof Error ? error.message : String(error), oom: false } });
    });
  }

  function cancelLoad() {
    if (s.engine.kind !== 'loading') return;
    cancelledModelRef.current = s.engine.modelId;
    setupAttempt.current++;
    loadAskedRef.current = null;
    dispatch({type: 'engineUnloadedByUser'});
    setLoadNotice('Start cancelled. Choose a model when you are ready.');
    void api.engineCancelLoad().catch(() => {});
  }

  function recoverWithQwen() {
    const text = draft.trim() || s.gen?.prompt || [...(s.chat?.messages ?? [])].reverse().find(m => m.role === 'user')?.text || '';
    preserveRecoveryPrompt(text);
    const starter = models.find(m => m.fit.class !== 'tooBig' && /qwen2[._-]5[._-]1[._-]5b[._-]instruct/i.test(`${m.name} ${m.path}`));
    if (starter) void startLoad(starter, false);
    else { requestRecommendedChat(text); onDiscover(); }
  }

  function browseModels() {
    if (s.engine.kind === 'loadFailed' || s.engine.kind === 'crashed' || s.engine.kind === 'notAvailable') {
      preserveRecoveryPrompt(draft.trim() || [...(s.chat?.messages ?? [])].reverse().find(message => message.role === 'user')?.text || '');
    }
    onDiscover();
  }

  async function send(text: string, regenerateMessageId: string | null = null, retried = false) {
    if (!currentModel || s.engine.kind !== "ready" || threadSwitchingRef.current || requireModelSelection || files.busy && !retried || sendingRef.current && !retried) return;
    const t = text.trim();
    if (containsSecret(t)) { setSendError(SECRET_NOTICE); return; }
    if (!t && !regenerateMessageId) return;
    const documents = files.state.documents;
    // Regenerate and Edit keep the files that turn was for (review r1): a regenerated answer must not search older files again.
    const turnIds = s.chat ? readLibraryFiles(s.chat.id).turns[regenerateMessageId ?? editingMessageId ?? ""] : undefined;
    const question = regenerateMessageId && s.chat ? promptFor(s.chat, regenerateMessageId) : t;
    const requestedFiles = turnIds && !mentionedFiles(question, documents).length ? documents.filter(d => turnIds.includes(d.id))
      : regenerateMessageId ? referencedFiles(question, documents) : filesForSend(t, documents, sentFiles);
    if (localRequestNeedsLargerModel({ ...currentModel, file: selectedModel?.path, sha256: selectedModel?.sha256 }, question, requestedFiles.length)) {
      setSendError(null);
      setHeldRequest({ modelId: currentModel.id, chatId: s.chat?.id });
      return;
    }
    setHeldRequest(null);
    const fileScope = chatWithFilesEnabled ? scopeMentions(question, requestedFiles, documents) : "";
    if (chatWithFilesEnabled && requestedFiles.some(d => d.image) && selectedModel?.vision !== true) {
      setSendError("This model cannot read images. Choose a vision model in the composer, or remove the image.");
      return;
    }
    const recovery = recoveredRetryRef.current;
    if (!regenerateMessageId && recovery?.chatId === s.chat?.id && recovery?.prompt === t) regenerateMessageId = recovery.messageId;
    const requestChatId = activeChatId.current;
    const requestModelId = activeModelId.current;
    const fileJobId = crypto.randomUUID();
    sendingRef.current = true;
    setSendPending(true);
    if (!retried) pendingSendEventsRef.current = [];
    setSendError(null);
    if (chatWithFilesEnabled && files.state.documents.length) files.beginSearch(fileJobId);
    try {
      // The native send clears this model's draft. Finish older queued writes
      // first so they cannot restore the already-sent prompt afterward.
      await draftWriter.flush().catch(() => {});
      const out = await api.chatSend({
        chatId: s.chat?.id ?? null,
        modelId: currentModel.id,
        modelName: currentModel.name,
        text: t,
        regenerateMessageId,
        fileJobId,
        ...(fileScope ? { fileScope } : {}),
        ...(editingMessageId && !regenerateMessageId ? { editMessageId: editingMessageId } : {}),
      });
      if (documents.length) {
        // Try again and Edit redo an older turn: a file attached since then stays unsent for the next message (review r2).
        const redo = !!regenerateMessageId || !!editingMessageId;
        const sent = new Set([...sentFilesFor(out.chat.id), ...(redo ? [] : documents.map(d => d.id))]);
        sentFileIds.current.set(out.chat.id, sent);
        const reply = out.chat.messages.findIndex(m => m.id === out.messageId);
        const asked = out.chat.messages.slice(0, Math.max(0, reply)).reverse().find(m => m.role === "user");
        const turn = [out.messageId, asked?.id].filter((id): id is string => !!id);
        saveLibraryFiles(out.chat.id, sent, turn, fileScope ? requestedFiles.map(d => d.id) : null);
      }
      if (activeChatId.current !== requestChatId || activeModelId.current !== requestModelId) return;
      const prompt = regenerateMessageId ? promptFor(out.chat, regenerateMessageId) : t;
      followTranscriptRef.current = true;
      setComposerNotice(out.notice ?? null);
      setModelSwitchNote(null);
      lastReplyId.current = out.messageId;
      dispatch({ type: "sendStarted", chat: out.chat, messageId: out.messageId, prompt, now: Date.now() });
      sendingRef.current = false;
      const earlyEvents = pendingSendEventsRef.current;
      pendingSendEventsRef.current = [];
      for (const event of earlyEvents) {
        if (event.type === 'crashed' && event.modelId === currentModel.id || 'chatId' in event && event.chatId === out.chat.id && 'messageId' in event && event.messageId === out.messageId) {
          dispatch({ type: 'engine', event, now: Date.now() });
        }
      }
      recoveredRetryRef.current = null;
      setEditingMessageId(null);
      setDraft("");
      draftsRef.current[currentModel.id] = "";
      void api.sessionSetActive({ chatId: out.chat.id });
      refreshThreads();
    } catch (e) {
      if (activeChatId.current !== requestChatId || activeModelId.current !== requestModelId) return;
      if (chatWithFilesEnabled || s.chat?.localOnly || s.chat?.messages.some(m => m.citations?.length)) setSendError(String(e));
      if (/vision|image|file|attachment|context|cancelled|message to edit|reply not found|question not found/i.test(String(e))) return;
      // Never drop what the user wrote. The text stays in the composer/draft
      // on every failure; when the engine is simply not ready YET, the message
      // is held and sent the moment it is.
      if (!String(e).includes("no_model_running") || regenerateMessageId) {
        dispatch({type: 'engine', now: Date.now(), event: {type: 'crashed', modelId: currentModel.id,
          reason: e instanceof Error ? e.message : String(e), oom: false}});
        return;
      }
      const st = await api.engineStatus().catch(() => null);
      if (st && st.state === "loading" && st.modelId === currentModel.id) {
        dispatch({ type: "sendDeferred", text: t, now: Date.now() });
      } else if (st && st.state === "ready" && st.modelId === currentModel.id && !retried) {
        // It became able to take it between the refusal and now: send again, once.
        await send(text, regenerateMessageId, true);
      } else {
        dispatch({type: 'engine', now: Date.now(), event: {type: 'loadFailed', modelId: currentModel.id, oom: false,
          reason: 'The model stopped before your message could be sent. Start it again or choose the recommended Qwen model.'}});
      }
    } finally { sendingRef.current = false; setSendPending(false); pendingSendEventsRef.current = []; files.endSearch(fileJobId); }
  }

  // A held message goes out as soon as the engine can take it.
  const due = fixture ? null : queuedSendDue(s);
  useEffect(() => {
    if (!due) return;
    dispatch({ type: "queuedSendTaken" });
    void send(due);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [due]);

  function onDraft(v: string) {
    setDraft(v);
    setHeldRequest(null);
    setMentionIndex(0);
    if (currentModel) {
      draftsRef.current[currentModel.id] = v;
      draftWriter.queue(currentModel.id, v);
    }
  }

  async function keep() {
    if (!s.chat) return;
    const last = [...s.chat.messages].reverse().find((m) => m.role === "assistant" && m.complete);
    if (!last) return;
    dispatch({ type: "keep" });
    try {
      // Write-before-confirm: the record returns only once it is on disk.
      const rec: AnswerRecord = await api.answersSave({
        question: promptFor(s.chat, last.id),
        answerText: splitReasoning(last.text).answer,
        programName: last.modelName ?? modelById(last.modelId)?.name ?? s.chat.modelName,
        sourceChatId: s.chat.id,
        sourceMessageId: last.id,
      });
      dispatch({ type: "keepResult", ok: !!rec.id });
    } catch {
      dispatch({ type: "keepResult", ok: false });
    }
  }

  function chatActionBusy() { return !!s.gen || sendingRef.current || files.busy || threadSwitchingRef.current; }

  async function pick(m: MeasuredModel, draftToCarry = draft) {
    if (chatActionBusy()) return;
    if (m.fit.class === "tooBig") {
      const gb = m.fit.needsBytes ? Math.max(1, Math.round(m.fit.needsBytes / GIB)) : 0;
      const machineGb = Math.round(m.fit.machineBytes / GIB);
      const id = await api.fitBiggestThatFits(m.id).catch(() => null);
      dispatch({ type: "fitFail", name: m.name, gb, machineGb, fits: modelById(id)?.name ?? null });
      return;
    }
    setRequireModelSelection(false);
    if (requestedModelRef.current !== m.id) consumeRequest();
    if (s.chat && s.chat.modelId !== m.id && chatAnsweredByModel(s.chat)) {
      setModelSwitchNote({ fromModel: s.chat.modelName, toModel: m.name });
    }
    if (s.engine.kind === "ready" && s.engine.modelId === m.id) {
      dispatch({ type: "closeSwitcher" });
      return;
    }
    if (s.engine.kind === 'loadFailed' || s.engine.kind === 'crashed' || s.engine.kind === 'notAvailable') {
      preserveRecoveryPrompt(draft.trim() || [...(s.chat?.messages ?? [])].reverse().find(message => message.role === 'user')?.text || '');
    }
    draftsRef.current[m.id] = draftToCarry;
    void persistDraft(m.id, draftToCarry).catch(() => {});
    startLoad(m, false);
  }

  async function deleteChat() {
    if (!s.chat || chatActionBusy()) return;
    const id = s.chat.id;
    threadSwitchingRef.current = true;
    setThreadSwitching(true);
    setSendError(null);
    try {
      await api.chatDelete(id); forgetLibraryFiles(id);
      deleteNativeWidgetState(id);
      dispatch({ type: "deleteChat" });
      setPillOpen(false);
      refreshThreads();
    } catch (e) { setSendError(`Could not delete chat: ${e instanceof Error ? e.message : String(e)}`); }
    finally { threadSwitchingRef.current = false; setThreadSwitching(false); }
  }

  async function deleteThreadById(id: string) {
    if (chatActionBusy()) return;
    if (s.chat?.id === id) {
      await deleteChat();
      return;
    }
    threadSwitchingRef.current = true;
    setThreadSwitching(true);
    setSendError(null);
    try {
      await api.chatDelete(id); forgetLibraryFiles(id);
      deleteNativeWidgetState(id);
      dispatch({ type: "clearDeleted" });
      refreshThreads();
    } catch (e) { setSendError(`Could not delete chat: ${e instanceof Error ? e.message : String(e)}`); }
    finally { threadSwitchingRef.current = false; setThreadSwitching(false); }
  }

  async function renameThread(id: string, title: string) {
    if (chatActionBusy()) return;
    const updated = await api.chatSetTitle(id, title).catch(() => null);
    if (!updated) return;
    if (activeChatId.current === id) dispatch({ type: "chatLoaded", chat: updated });
    refreshThreads();
  }

  async function applyQuickPreset(systemPrompt: string, label: string) {
    if (!s.chat) return;
    setPresetNotice(null);
    const updated = await api.chatSetSystemPrompt(s.chat.id, systemPrompt).catch(() => null);
    if (!updated) return;
    dispatch({ type: "chatLoaded", chat: updated });
    setPresetNotice(`${label} instructions saved to this chat.`);
    refreshThreads();
  }

  async function selectThread(chat: ChatT) {
    if (chatActionBusy()) return;
    threadSwitchingRef.current = true;
    setThreadSwitching(true);
    setSystemEditOpen(false);
    try {
      const selected = fixture ? chat : (await api.chatsGet()).chats.find(c => c.id === chat.id);
      if (!selected) throw new Error("This chat is no longer in history.");
      dispatch({ type: "chatLoaded", chat: selected });
      const m = modelById(selected.modelId);
      setRequireModelSelection(!m);
      if (!m) { setComposerNotice("This chat’s saved model is unavailable. Choose a local model to continue."); dispatch({ type: "openSwitcher" }); }
      else if (s.engine.kind !== "ready" || s.engine.modelId !== selected.modelId) await startLoad(m, false);
      await api.sessionSetActive({ chatId: selected.id, modelId: selected.modelId });
    } catch (e) { setSendError(e instanceof Error ? e.message : String(e)); }
    finally { threadSwitchingRef.current = false; setThreadSwitching(false); }
  }

  async function newThread() {
    if (chatActionBusy()) return false;
    setSystemEditOpen(false);
    if (!currentModel) {
      dispatch({ type: "openSwitcher" });
      return false;
    }
    threadSwitchingRef.current = true;
    setThreadSwitching(true);
    try {
      const c = await api.chatNew({ modelId: currentModel.id, modelName: currentModel.name });
      dispatch({ type: "chatLoaded", chat: c });
      onDraft("");
      setEditingMessageId(null);
      setRequireModelSelection(false);
      setModelSwitchNote(null);
      await api.sessionSetActive({ chatId: c.id, modelId: c.modelId });
      refreshThreads();
      return true;
    } catch (e) { setSendError(e instanceof Error ? e.message : String(e)); return false; }
    finally { threadSwitchingRef.current = false; setThreadSwitching(false); }
  }

  function mentionFile(name: string) {
    onDraft(insertFileMention(draft, name));
    inputRef.current?.focus();
  }

  async function submitDraft() {
    const command = composerCommand(draft);
    if (!command) { await send(draft); return; }
    setSendError(null);
    try {
      if (command.name === "new" || command.name === "clear") {
        if (await newThread()) setComposerNotice(command.name === "clear" ? "Context cleared. Your previous chat is saved in history." : null);
      } else if (command.name === "model") {
        onDraft("");
        const query = command.argument.toLowerCase();
        const found = query ? models.find(m => m.id.toLowerCase() === query || m.name.toLowerCase() === query) : undefined;
        if (found) await pick(found, "");
        else { dispatch({ type: "openSwitcher" }); if (query) setComposerNotice(`Choose a model for “${command.argument}”.`); }
      } else if (command.name === "system") {
        const id = await ensureFileChat();
        if (command.argument) {
          await saveSystemPrompt(id, command.argument);
          setComposerNotice("System instructions saved for this chat.");
        } else { setSystemDraft(s.chat?.systemPrompt ?? ""); setSystemEditOpen(true); }
        onDraft("");
      }
    } catch (e) { setSendError(e instanceof Error ? e.message : String(e)); }
  }


  async function exportThread() {
    if (!s.chat || s.chat.messages.length === 0) { setComposerNotice("There is nothing to export yet. Send a message first."); return; }
    setComposerNotice(await saveChatExport(exportFilename(s.chat.id), chatToMarkdown(s.chat)));
  }

  async function saveSystemPrompt(chatId: string, text: string) {
    const updated = await api.chatSetSystemPrompt(chatId, text);
    if (activeChatId.current === chatId) dispatch({ type: "chatLoaded", chat: updated });
    refreshThreads();
  }

  async function undo() {
    if (!s.deleted || chatActionBusy()) return;
    const c = s.deleted;
    threadSwitchingRef.current = true;
    setThreadSwitching(true);
    setSendError(null);
    try {
      await api.chatRestore(c);
      restoreNativeWidgetState(c.id);
      // Restored attachments must exist before the chat change reloads them.
      dispatch({ type: "undoDelete" });
      refreshThreads();
    } catch (e) { setSendError(`Could not restore chat: ${e instanceof Error ? e.message : String(e)}`); }
    finally { threadSwitchingRef.current = false; setThreadSwitching(false); }
  }

  const modelThreads = useMemo(() => chatThreadsEnabled ? [...threadCatalog].sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)) : [], [chatThreadsEnabled, threadCatalog]);
  const selectSidebarThread = useCommittedCallback((chat: ChatT) => { void selectThread(chat); });
  const newSidebarThread = useCommittedCallback(() => { void newThread(); });
  const renameSidebarThread = useCommittedCallback((id: string, title: string) => { void renameThread(id, title); });
  const deleteSidebarThread = useCommittedCallback((id: string) => { void deleteThreadById(id); });
  const toggleMessage = useCommittedCallback((id: string) => setThinkingOpen(open => ({ ...open, [id]: !open[id] })));
  const retryMessage = useCommittedCallback(async (id: string) => {
    const message = s.chat?.messages.find(m => m.id === id);
    if (message?.lengthLimited) {
      const status = await api.engineStatus().catch(() => null);
      await send(continuationRequest(message, status?.contextTokens ?? 4096));
    }
    else void send("", id);
  });
  const messageRetryDisabled = !!(clusterStart && !clusterStart.error) || files.busy || sendPending || threadSwitching || requireModelSelection || (runsAcrossMacs && (files.state.documents.length > 0 || s.chat?.localOnly === true)) || !composerEnabled(s);
  const lastReplyId = useRef<string | null>(null);
  const [communityStar, setCommunityStar] = useState(false);
  useEffect(() => {
    if (!launchLinks || !isTauri || fixture || runsAcrossMacs || s.gen || !lastReplyId.current) return;
    const reply = s.chat?.messages.find(message => message.id === lastReplyId.current);
    if (reply?.complete && !reply.stopped && !reply.lengthLimited && splitReasoning(reply.text).answer.trim()) {
      if (claimStarCard(localStorage, reply.id)) setCommunityStar(true);
    }
  }, [fixture, runsAcrossMacs, s.gen, s.chat]);
  const renderMsg = useCallback((message: ChatMessage) => <ChatMessageRow chatId={s.chat?.id} key={message.id} message={message} expanded={!!thinkingOpen[message.id]} onToggle={toggleMessage} onRetry={retryMessage} retryDisabled={messageRetryDisabled} onOpenSource={setOpenSource}/>, [s.chat?.id, thinkingOpen, toggleMessage, retryMessage, messageRetryDisabled]);

  // ------------------------------------------------------------ render

  const tag = reviewTag ? <div className="dev-tag">{reviewTag}</div> : null;

  // W5 — no models: NO indicator, NO switcher, NO input chrome.
  if (models.length === 0) {
    return (
      <div className="chat">
        {tag}
        <div className="thread">
          <div className="empty">
            <h1>{W3.L07_A}</h1>
            <p className="try" style={{ fontStyle: "normal" }}>{W3.L07_B}</p>
            <button className="btn" onClick={onDiscover}>
              {W3.L07_ACTION}
            </button>
            <p className="quiet">Using Ollama? Start it on this computer, then refresh.</p>
            <button type="button" className="link" onClick={() => void refreshLocalModels()}>Refresh local models</button>
            {localModelsNotice ? <p className="quiet" role="status">{localModelsNotice}</p> : null}
          </div>
        </div>
      </div>
    );
  }

  const eng = s.engine;
  const now = s.now;
  const clusterBlocksComposer = clusterStart && !clusterStart.error;
  const privateFilesOnSharedEngine = runsAcrossMacs && (files.state.documents.length > 0 || s.chat?.localOnly === true);
  const controlsBusy = !!s.gen || sendPending || files.busy || threadSwitching;
  const inputEnabled = !clusterBlocksComposer && !files.busy && !sendPending && !threadSwitching && !requireModelSelection && !privateFilesOnSharedEngine && composerEnabled(s);
  const inputDraftEnabled = !clusterStart && eng.kind === "ready" && !sendPending && !threadSwitching && !privateFilesOnSharedEngine;
  const showThread = !!s.chat && s.chat.messages.length > 0;
  const narr = s.gen ? genNarration(s.gen, now) : null;

  const indicator = (() => {
    if (clusterStart) return <span>{clusterStart.model.name} · Setup for paired computers</span>;
    switch (eng.kind) {
      case "ready":
        return (
          <button className="chip" disabled={controlsBusy} onClick={() => dispatch({ type: "openSwitcher" })} aria-haspopup="dialog">
            <span className="dot-on">●</span> {W3.L14(uxPolishOn() ? friendlyModelName(eng.modelName) : eng.modelName).slice(2)}
          </button>
        );
      case "loading": {
        const eta = earnedEtaSeconds(eng, now);
        const text = eng.switchingFrom !== null
          ? W3.L11(eng.modelName)
          : eta !== null
            ? W3.L15(eng.modelName, eta)
            : W3.L15_NO_NUMBER(eng.modelName);
        return <span className="loading">{text}</span>;
      }
      default:
        return (
          <button className="chip" disabled={controlsBusy} onClick={() => dispatch({ type: "openSwitcher" })} aria-haspopup="dialog">
            <span className="hollow">{W3.NEW04_INDICATOR}</span>
          </button>
        );
    }
  })();

  const messages = (s.chat?.messages ?? []).map(m => m.role === "assistant" && !m.modelName && m.modelId === s.chat?.modelId ? { ...m, modelName: s.chat?.modelName } : m);
  const lastAssistant = [...messages].reverse().find((m) => m.role === "assistant");
  const mentions = chatWithFilesEnabled ? mentionSuggestions(draft, files.state.documents) : [];
  const visionModel = models.find(m => m.vision === true && m.fit.class !== "tooBig");
  const draftFiles = filesForSend(draft, files.state.documents, sentFiles);
  const needsVision = chatWithFilesEnabled && draftFiles.some(d => d.image) && selectedModel?.vision !== true;
  const tokRate = chatThreadsEnabled ? headerTokensPerSec(s.gen, now) : null;

  return (
    <div className={`${chatThreadsEnabled ? "chat chat--threads" : "chat"}${draggingFiles && chatWithFilesEnabled ? " chat--file-drop" : ""}`}
      onDragOver={e => { if (chatWithFilesEnabled && e.dataTransfer.types.includes("Files")) { e.preventDefault(); setDraggingFiles(true); } }}
      onDragLeave={e => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDraggingFiles(false); }}
      onDrop={e => { if (chatWithFilesEnabled && e.dataTransfer.types.includes("Files")) { e.preventDefault(); setDraggingFiles(false); if (!isTauri) void files.attachBlobs(transferFiles(e.dataTransfer)); } }}
    >
      {draggingFiles && chatWithFilesEnabled ? <div className="attachment-drop-zone" role="status"><strong>Drop files to attach</strong><span>PDF, documents, text and images</span></div> : null}
      {tag}
      {s.relaunchBanner ? (
        <div className="banner" role="status">
          <span>{W3.L28}</span>
          <button className="link" onClick={() => dispatch({ type: "dismissBanner" })}>
            Dismiss
          </button>
        </div>
      ) : null}
      {chatThreadsEnabled ? (
        <ThreadHeader
          modelName={currentModel?.name ?? null}
          deviceReady={eng.kind === "ready"}
          tokensPerSec={tokRate}
          onOpenSwitcher={() => dispatch({ type: "openSwitcher" })}
          onExport={() => { void exportThread(); }}
          canExport={!!s.chat && showThread}
          switcherDisabled={controlsBusy}
        />
      ) : (
        <div className="indicator">{indicator}</div>
      )}

      <div className="chat-threads-pane">
        {chatThreadsEnabled ? (
          <ThreadSidebar
            threads={modelThreads}
            activeId={s.chat?.id ?? null}
            onSelect={selectSidebarThread}
            onNew={newSidebarThread}
            onRename={renameSidebarThread}
            onDelete={deleteSidebarThread}
            disabled={controlsBusy}
          />
        ) : null}
        <div
          className="thread"
          role="region" aria-label="Conversation" tabIndex={0}
          onScroll={(event) => { followTranscriptRef.current = nearTranscriptTail(event.currentTarget, transcriptTailId.current); }}
          ref={bindThreadRoot}
        >
        <div className="thread-inner">
          {/* L-W3-25 GPU→CPU narrated once, quietly, under the indicator. */}
          {eng.kind === "ready" && s.cpuFallbackShow ? <p className="quiet">{slot(W3.L25)}</p> : null}

          {chatThreadsEnabled && modelSwitchNote ? (
            <div className="model-switch-note" role="status">
              <p>
                {modelSwitchNote.toModel} will answer in this chat. Your messages and attachments stay here.
              </p>
              <button type="button" className="link" onClick={() => setModelSwitchNote(null)}>Dismiss</button>
            </div>
          ) : null}

          {clusterStart && <ClusterStartConfirmation
            model={clusterStart.model}
            setup={clusterStart.preparing
              ? (clusterView?.setup?.modelId === clusterStart.model.id && clusterView.setup.phase !== "ready" ? clusterView.setup : null)
              : clusterStart.setup ?? (clusterView?.setup?.modelId === clusterStart.model.id ? clusterView.setup : null)}
            preparing={clusterStart.preparing}
            error={clusterStart.error}
            continueWithoutName={clusterStart.error
              ? clusterView?.peers.find(p => clusterStart.error!.includes(p.name))?.name ?? clusterView?.topology?.peerName ?? null
              : null}
            onRetry={() => void startLoad(clusterStart.model, clusterStart.resume)}
            onContinueWithout={clusterStart.error ? () => {
              const peer = clusterView?.peers.find(p => clusterStart.error!.includes(p.name)) ?? clusterView?.peers.find(p => p.id === clusterView?.topology?.peerId);
              if (peer) setExcludedClusterPeers(ids => [...ids, peer.id]);
              setClusterStart(null);
              void startLoad(clusterStart.model, clusterStart.resume);
            } : undefined}
            onStart={() => void prepareAndStartCluster()}
            onCancel={() => void cancelClusterSetup()}
          />}

          {/* W2 / C-A1 / C-B2 — loading narration */}
          {loadNotice ? <p role="status">{loadNotice}</p> : null}
          {eng.kind === "loading" ? (
            <div className="narration" role="status" aria-live="polite">
              {/* C-B2 binds a COMPLETE history handover: withheld when this chat's last
                  measured turn already had its oldest turns dropped (P1-13). */}
              {eng.switchingFrom !== null && !(s.context && s.chat && s.context.chatId === s.chat.id && s.context.full) ? <p>{W3.CB2(eng.modelName)}</p> : null}
              {eng.firstLoad && eng.switchingFrom === null ? <p>{W3.CA1}</p> : null}
              <p className="phase">{eng.phases[eng.phases.length - 1] === 'warmingUp' ? W3.L16_B : eng.phases[eng.phases.length - 1] === 'loadingFile' ? W3.L16_A : eng.phases[eng.phases.length - 1] === 'streamingExperts' ? 'Loading with expert streaming from your SSD. The first reply will be slow.' : 'Waiting for the model to start.'}</p>
              <p className="phase">{Math.max(0, Math.floor((now - eng.startedAt) / 1000))} seconds so far</p>
              {loadSlipped(eng, now) ? <p className="phase">{W3.L17}</p> : null}
              {loadStalled(eng, now) ? (
                <>
                  <p className="phase">{W3.STALLED_WAIT(eng.modelName)}</p>
                  <button className="link" onClick={() => dispatch({ type: "openSwitcher" })}>
                    {W3.STALLED_WAIT_QUIET}
                  </button>
                </>
              ) : null}
              {clusterView?.setup?.modelId === eng.modelId && <ClusterSetupProgress setup={clusterView.setup} />}
              <div className="cancel">
                <button className="link" onClick={cancelLoad}>
                  {W3.L16_CANCEL}
                </button>
              </div>
            </div>
          ) : null}

          {/* W16 — closed mid-answer last time */}
          {s.interrupted && s.chat && s.interrupted.chatId === s.chat.id ? (
            <div className="state-card" role="status">
              <p className="b">{W3.L27(s.interrupted.modelName)}</p>
              <div className="actions">
                <button
                  className="btn-sm"
                  onClick={() => {
                    const m = modelById(s.chat?.modelId) ?? models[0];
                    dispatch({ type: "dismissInterrupted" });
                    startLoad(m, true);
                  }}
                >
                  {W3.L12_ACTION}
                </button>
                <button className="link" onClick={() => dispatch({ type: "openSwitcher" })}>
                  {W3.L12_QUIET}
                </button>
              </div>
            </div>
          ) : null}

          {/* W6 — no model running */}
          {eng.kind === "idle" && !showThread ? (
            <div className="empty">
              <p className="try" style={{ fontStyle: "normal" }}>{W3.NEW04_STATUS}</p>
              <button className="btn" onClick={() => dispatch({ type: "openSwitcher" })}>
                {W3.NEW04_ACTION}
              </button>
            </div>
          ) : null}

          {/* Honest no-engine state (NotWired build) — [UNLOCKED] copy, flagged. */}
          {eng.kind === "notAvailable" ? (
            <div className="state-card wide" role="alert">
              <p className="b">{W3.L52_NO_ENGINE}</p>
              <p className="q mono-reason">{eng.reason}</p>
              <button className="btn-sm" onClick={recoverWithQwen}>Use recommended Qwen</button>
            </div>
          ) : null}

          {/* C-A5b — model fails to load */}
          {eng.kind === "loadFailed" ? (
            <div className="state-card wide" role="alert">
              <p className="t">{W3.CA5B_A(eng.modelName)}</p>
              <div className="actions">
                <button className="btn-sm" onClick={recoverWithQwen}>Use recommended Qwen</button>
                <button className="link" onClick={() => startLoad({ id: eng.modelId, name: eng.modelName }, true)}>
                  {W3.CA5B_ACTION}
                </button>
                <button className="link" onClick={() => dispatch({ type: "openSwitcher" })}>
                  {W3.CA5B_QUIET}
                </button>
              </div>
              <details><summary>What happened?</summary><p className="b mono-reason">{eng.reason}</p></details>
              <p className="q">Your message stays available when you choose another model.</p>
            </div>
          ) : null}

          {/* W1 — empty chat, engine running */}
          {eng.kind === "ready" && !showThread ? (
            <div className="empty">
              <h1>{files.state.documents.length ? "Ask about your files" : W3.L01}</h1>
              <p className="try">{files.state.documents.length ? "Ask a question about the files you’ve added." : W3.L03}</p>
              <p className="hedge">{files.state.documents.length ? "The model can be wrong. Check the cited passages." : W3.L05}</p>
              {s.feelCaptionPending ? (
                <p className="quiet" style={{ marginTop: 22 }}>
                  {W3.L19} {slot(deviceLine(eng.device, cpuFaster))}
                </p>
              ) : null}
            </div>
          ) : null}

          {/* W7/W8/W11/W12 — the thread */}
          {showThread
            ? chatThreadsEnabled
              ? (
                <VirtualizedTranscript
                  messages={messages}
                  scrollRoot={threadScrollEl}
                  renderMessage={renderMsg}
                />
              )
              : messages.map((m) => renderMsg(m))
            : null}

          {/* W8 / W9 / W10 — generation status (role=status, ≤3 announcements) */}
          {s.gen && narr ? (
            <div className="status-line" role="status" aria-live="polite">
              {narr.kind === "answering" ? <span>{W3.ANSWERING}</span> : null}
              {narr.kind === "slowFirst" ? (
                <>
                  <span>{s.measuredSlow ? W3.NEW01_SLOW : W3.NEW01}</span>
                  <span className="elapsed">{W3.CA3A(narr.elapsedS)}</span>
                </>
              ) : null}
              {narr.kind === "stall" ? <span>{W3.CA3B}</span> : null}
            </div>
          ) : null}

          {communityStar && !s.gen ? <CommunityStarCard onDismiss={() => setCommunityStar(false)} /> : null}
          {/* W13 / W14 — post-answer keep loop, once per session */}
          <ZeroMeter chatId={s.chat?.id ?? null} hasReply={messages.some(m => m.role === 'assistant' && m.complete && !!splitReasoning(m.text).answer.trim())} />
          {lastAssistant?.complete && !s.gen ? (
            <details className="pa-card answer-excerpt">
              <summary>Chats save automatically. Save an answer excerpt</summary>
              {s.pa === "saved" ? (
                <>
                  <p className="t">{W3.PA6}</p>
                  <button className="link strong" onClick={onLibrary}>
                    {W3.PA7}
                  </button>
                </>
              ) : (
                <>

                  <p className="b">Saved answers are excerpts you choose to keep in Library.</p>
                  <div className="actions">
                    <button className="btn-sm" onClick={keep} disabled={s.pa === "saving"}>
                      {W3.PA3}
                    </button>
                  </div>
                  {s.pa === "failed" ? <p className="q">{W3.SAVE_FAILED}</p> : null}
                </>
              )}
            </details>
          ) : null}


          {/* W15 / W17 — crash / OOM, thread preserved above */}
          {eng.kind === "crashed" ? (
            eng.oom ? (
              // W5-OOM (frame w5_oom_stillhere): headline · persistence body · primary
              // switch · quiet {fits} line · quieter retry · what happened. {fits} is
              // the live biggestThatFits; with none, no switch is offered.
              <div className="state-card wide oom-card" role="alert" data-chat-recovery>
                <p className="t">{W3.L22_A(eng.modelName)}</p>
                <p className="b">{W3.L22_BODY}</p>
                {fitsName ? (
                  <>
                    <div className="actions">
                      <button
                        className="btn-sm"
                        onClick={() => {
                          const m = models.find((x) => x.name === fitsName);
                          if (m) startLoad(m, true);
                        }}
                      >
                        {W3.L22_ACTION(fitsName)}
                      </button>
                    </div>
                    <p className="b quiet-line">{slot(W3.L22_B(fitsName))}</p>
                  </>
                ) : null}
                <p className="quieter">
                  <button className="link" onClick={() => startLoad({ id: eng.modelId, name: eng.modelName }, true)}>
                    {W3.L22_QUIET_1(eng.modelName)}
                  </button>
                  <span aria-hidden="true"> · </span>
                  <button className="link" aria-expanded={whatOpen} onClick={() => setWhatOpen((v) => !v)}>
                    {W3.L22_QUIET_2}
                  </button>
                </p>
                {whatOpen ? (
                  <>
                    {eng.duringLoad ? <p className="q">{W3.L53_COULDNT_START}</p> : null}
                    <p className="q mono-reason">{eng.reason}</p>
                  </>
                ) : null}
              </div>
            ) : (
              <div className="state-card wide" role="alert" data-chat-recovery>
                <p className="t">{W3.L12_A(eng.modelName)}</p>
                  <p className="q">Choose another model to retry your message.</p>
                <div className="actions">
                  <button className="btn-sm" onClick={recoverWithQwen}>Use recommended Qwen</button>
                  <button className="link" onClick={() => startLoad({ id: eng.modelId, name: eng.modelName }, true)}>
                    {W3.L12_ACTION}
                  </button>
                  <button className="link" onClick={() => dispatch({ type: "openSwitcher" })}>
                    {W3.L12_QUIET}
                  </button>
                </div>
                <details><summary>What happened?</summary><p className="b mono-reason">{eng.reason}</p></details>
              </div>
            )
          ) : null}

          {/* W25 — persistent undo toast */}
          {s.deleted ? (
            <div className="toast-persist" role="status">
              <span>{W3.NEW07}</span>
              <button onClick={undo} disabled={controlsBusy}>{W3.NEW07_ACTION}</button>
            </div>
          ) : null}
        </div>
        </div>
      </div>

      {/* Orchestration phase 1: the device guard stopped the answer (quiet row, never a banner). */}
      {s.guardNote && !s.gen ? <div className="pressure-row" role="status"><p className="pr-main">{s.guardNote}</p></div> : null}

      {/* W18 / C-C1 — memory-pressure quiet row (never a banner, never blocks) */}
      {s.pressure && (s.gen !== null || eng.kind === "ready") && currentModel && !((selectedModel?.sizeBytes ?? Infinity) < PRESSURE_MIN_MODEL_BYTES) ? (
        <div className="pressure-row" role="status">
          {/* A total-RAM fit estimate does not establish a better model under current pressure. */}
          <p className="pr-main">{slot(W3.L58_PRESSURE)}</p>
          <p>{W3.L58_ADVICE}</p>
          <button className="link" onClick={() => dispatch({ type: "openSwitcher" })}>
            {W3.L12_QUIET}
          </button>
        </div>
      ) : null}

      {/* DA-12a / DA-12b — context fill, bound to the engine's measurement (drop-oldest policy). */}
      {(() => {
        const row = contextRow(s);
        if (!row || !currentModel) return null;
        const fresh = () => dispatch({ type: "chatLoaded", chat: null });
        return row === "early" ? (
          <div className="context-row" role="status">
            <span>{W3.DA12A(currentModel.name)}</span>{" "}
            <button className="link" onClick={fresh}>
              {W3.DA12_FRESH}
            </button>
          </div>
        ) : (
          <div className="context-row full" role="status">
            <p>{W3.DA12B(currentModel.name)}</p>
            <div className="actions">
              <button className="btn-sm" onClick={fresh}>
                {W3.DA12_FRESH}
              </button>
              <button className="link" onClick={() => dispatch({ type: "contextKeepGoing" })}>
                {W3.DA12B_KEEP}
              </button>
            </div>
          </div>
        );
      })()}

      {features024.presets && s.chat ? <PromptPresets key={s.chat.id} chatId={s.chat.id} value={s.chat.systemPrompt ?? ""} disabled={!!s.gen || !!s.chat.generating} onSave={saveSystemPrompt} /> : chatThreadsEnabled && s.chat ? (
        <SystemPromptEditor
          chatId={s.chat.id}
          value={s.chat.systemPrompt ?? ""}
          disabled={!inputEnabled && !!s.gen}
          onSave={saveSystemPrompt}
        />
      ) : null}

      {currentModel && !currentModel.id.startsWith("account:") && !currentModel.id.startsWith("ollama:") ? <div className="thinking-choice">
        <button type="button" className="btn-quiet" aria-pressed={/(?:^|\n)\s*\/think\s*$/.test(s.chat?.systemPrompt ?? "")} disabled={!!s.gen || !!s.chat?.generating || sendPending} onClick={async () => {
          try {
            const id = s.chat?.id ?? await ensureFileChat();
            const system = s.chat?.systemPrompt ?? "";
            const on = /(?:^|\n)\s*\/think\s*$/.test(system);
            const clean = system.replace(/(?:^|\n)\s*\/(?:no_think|think)\s*$/g, "").trimEnd();
            await saveSystemPrompt(id, [clean, on ? "/no_think" : "/think"].filter(Boolean).join("\n"));
          } catch (e) { setSendError(String(e)); }
        }}>Think longer</button>
        <span className="quiet">Thinking uses up to 60 seconds or 1,500 tokens, then answers.</span>
      </div> : null}

      {/* composer */}
      <div className="composer">
        {heldRequest && heldRequest.modelId === currentModel?.id && heldRequest.chatId === s.chat?.id && <LargerModelCard />}
        {sendError ? <p className="file-error file-send-error" role="alert">{sendError}</p> : null}
        {composerNotice ? <p className="composer-action-notice" role="status"><ChatExportNotice notice={composerNotice}/><button type="button" className="link" aria-label="Dismiss composer notice" onClick={() => setComposerNotice(null)}>Dismiss</button></p> : null}
        {editingMessageId ? <div className="composer-action-notice" role="status">Editing your previous message. Sending replaces the replies after it.<button type="button" className="link" onClick={() => { setEditingMessageId(null); onDraft(""); }}>Cancel edit</button></div> : null}
        {systemEditOpen ? <form className="composer-system-editor" onSubmit={e => { e.preventDefault(); void ensureFileChat().then(id => saveSystemPrompt(id, systemDraft)).then(() => { setSystemEditOpen(false); setComposerNotice("System instructions saved for this chat."); }).catch(e => setSendError(String(e))); }}>
          <label>System instructions<textarea autoFocus value={systemDraft} onChange={e => setSystemDraft(e.target.value)} rows={3} aria-label="System instructions for this chat" /></label>
          <button type="submit" className="btn-sm">Save instructions</button><button type="button" className="link" onClick={() => setSystemEditOpen(false)}>Cancel</button>
        </form> : null}
        {mentions.length ? <div id="file-mention-options" className="composer-suggestions" role="listbox" aria-label="Reference an attached file">{mentions.map((file, index) => <button type="button" role="option" aria-selected={index === mentionIndex} id={`file-mention-${index}`} key={file.id} onMouseDown={e => e.preventDefault()} onClick={() => mentionFile(file.name)}>{file.name}</button>)}</div> : null}
        {/^\/[a-z]*$/.test(draft) ? <div className="composer-suggestions" aria-label="Chat commands">{([['new', 'Start a new chat'], ['model', 'Switch model'], ['clear', 'Start with clear context'], ['system', 'Edit instructions']] as const).filter(([name]) => `/${name}`.startsWith(draft)).map(([name, label]) => <button type="button" key={name} onClick={() => { onDraft(`/${name}`); inputRef.current?.focus(); }}><strong>/{name}</strong> {label}</button>)}</div> : null}
        <div className="composer-card">
          {chatWithFilesEnabled ? <div className="composer-extras">
            <FilePanel composer context={{model: currentModel?.name ?? "Choose a model", includedIds: draftFiles.map(d => d.id), vision: selectedModel?.vision === true}} files={files} disabled={!currentModel || controlsBusy || !!clusterStart} shared={runsAcrossMacs} onMention={mentionFile}/>
            {needsVision ? <div className="attachment-vision-notice" role="status">
              <span>{currentModel?.name ?? "This model"} cannot read images. Choose a vision model to include them.</span>
              {visionModel ? <button type="button" className="btn-sm" disabled={controlsBusy} onClick={() => void pick(visionModel)}>Use {visionModel.name}</button> : <button type="button" className="btn-sm" onClick={() => void refreshLocalModels()}>Refresh local models</button>}
            </div> : null}
          </div> : null}
        <div className="composer-inner" aria-disabled={!inputDraftEnabled}>
          {chatWithFilesEnabled ? <AttachmentMenu inline files={files} disabled={!currentModel || controlsBusy || !!clusterStart} shared={runsAcrossMacs}/> : null}
          <textarea
            ref={inputRef}
            className="chat-input"
            rows={1}
            value={inputDraftEnabled || files.busy ? draft : s.queuedSend ?? ""}
            disabled={!inputDraftEnabled}
            placeholder={inputDraftEnabled ? (showThread ? W3.L02_FOLLOWUP : W3.L02) : ""}
            onChange={(e) => onDraft(e.target.value)}
            onPaste={e => {
              if (!chatWithFilesEnabled) return;
              const incoming = transferFiles(e.clipboardData);
              // Plain text, including long content, keeps the browser's normal
              // selection/undo behavior. Files never discard accompanying text.
              if (!incoming.length) return;
              e.preventDefault();
              const text = e.clipboardData.getData("text/plain");
              if (text) {
                pastedCaret.current = e.currentTarget.selectionStart + text.length;
                onDraft(insertPastedText(draft, text, e.currentTarget.selectionStart, e.currentTarget.selectionEnd));
              }
              void files.attachBlobs(incoming);
            }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return;
              if (e.key === "Escape") { if (s.gen) void api.engineStop(); else if (editingMessageId) { setEditingMessageId(null); onDraft(""); } return; }
              if (mentions.length && ["ArrowDown", "ArrowUp", "Tab"].includes(e.key)) {
                e.preventDefault();
                if (e.key === "Tab") mentionFile(mentions[mentionIndex]?.name ?? mentions[0].name);
                else setMentionIndex((index) => (index + (e.key === "ArrowDown" ? 1 : -1) + mentions.length) % mentions.length);
                return;
              }
              if (inputDraftEnabled && e.key === "ArrowUp" && !draft && !s.gen) {
                const previous = [...messages].reverse().find(message => message.role === "user");
                if (previous) { e.preventDefault(); setEditingMessageId(previous.id); onDraft(previous.text); }
                return;
              }
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                if (mentions.length) mentionFile(mentions[mentionIndex]?.name ?? mentions[0].name);
                else if (inputEnabled) void submitDraft();
              }
            }}
            aria-label={W3.L01}
            aria-describedby={!showThread ? "chat-composer-help" : undefined}
            aria-controls={mentions.length ? "file-mention-options" : undefined}
          />
          {s.gen ? <button type="button" className="btn chat-send" onClick={() => void api.engineStop()}>Stop</button> : <button className="btn chat-send send-message" disabled={!inputEnabled || !draft.trim() || needsVision && !composerCommand(draft)} onClick={() => void submitDraft()}>Send</button>}
        </div>
        </div>
        {chatWithFilesEnabled ? <ContextBudget chat={s.chat} draft={draft} documents={files.state.documents} capacity={selectedModel?.contextTokens ?? 4096} fixture={!!fixture} editMessageId={editingMessageId ?? undefined} /> : null}
        {!showThread ? <p id="chat-composer-help" className="composer-keyboard-help">Enter to send · Shift+Enter for newline · ↑ to edit · / for commands</p> : null}
        <div className="composer-note"><button className="pill" aria-pressed={pillOpen} onClick={() => setPillOpen((v) => !v)}>
            {runsAcrossMacs ? W3.L04_CLUSTER : slot(W3.L04)}
          </button>
        </div>
        {pillOpen ? (
          <div className="pill-body">
            {runsAcrossMacs ? W3.L06_A_CLUSTER : W3.L06_A} {slot(W3.L06_B)}{" "}
            {!runsAcrossMacs && eng.kind === "ready" ? <span data-testid="pill-device">{slot(deviceLine(eng.device, cpuFaster))} </span> : null}
            {chatThreadsEnabled && s.chat ? (
              <>
                <ChatQuickPresets
                  disabled={!inputEnabled || !!s.gen}
                  onPick={(prompt, label) => { void applyQuickPreset(prompt, label); }}
                />
                {presetNotice ? <p className="quiet" role="status">{presetNotice}</p> : null}
                <button type="button" className="link" onClick={() => exportThread()}>
                  Export chat as Markdown
                </button>
              </>
            ) : null}
            {s.chat ? (
              <button className="link" onClick={deleteChat} disabled={controlsBusy}>
                {W3.L06_DELETE}
              </button>
            ) : null}
          </div>
        ) : null}
      </div>

      {openSource && s.chat ? <SourceReader chatId={s.chat.id} citation={openSource} onClose={() => setOpenSource(null)} fixture={fixture?.sourcePage} /> : null}

      {/* W19 / W21 — keyboard-accessible switcher sheet. */}
      {s.switcherOpen ? (
        <>
          <div className="sheet-backdrop" onClick={() => dispatch({ type: "closeSwitcher" })} />
          <FocusedDialog className="sheet" aria-label={W3.L10} onClose={() => dispatch({ type: "closeSwitcher" })}>
            <h3>{W3.L10}</h3>
            <div className="local-model-refresh"><button type="button" className="link" onClick={() => void refreshLocalModels()}>Refresh local models</button>{localModelsNotice ? <p role="status">{localModelsNotice}</p> : null}</div>
            {s.fitFail ? (
              <div className="state-card" role="alert" style={{ margin: "8px 0" }}>
                <p className="b">{slot(W3.L24_A(s.fitFail.name, s.fitFail.gb, s.fitFail.machineGb))}</p>
                <div className="actions">
                  {s.fitFail.fits ? (
                    <button
                      className="btn-sm"
                      onClick={() => {
                        const m = models.find((x) => x.name === s.fitFail?.fits);
                        if (m) startLoad(m, false);
                      }}
                    >
                      {W3.L24_ACTION(s.fitFail.fits)}
                    </button>
                  ) : null}
                  <button className="link" onClick={() => dispatch({ type: "closeFitFail" })}>
                    {W3.L24_QUIET}
                  </button>
                </div>
              </div>
            ) : null}
            {switcherRows(models, eng.kind === "ready" ? eng.modelId : null).map(({ model: m, running, tooBig }) => {
              const purpose = m.purpose || "";
              const note = running ? W3.L23_RUNNING(m.name, purpose) : tooBig ? slot(W3.L23_TOOBIG(m.name, purpose)) : m.fit.class === 'unknown' ? W3.L23_UNKNOWN(m.name, purpose) : W3.L23_FITS(m.name, purpose);
              // The lock is one sentence; the frame splits name / rest.
              const rest = note.slice(m.name.length + 3);
              return (
                <button className="sheet-row" key={m.id} disabled={controlsBusy} onClick={() => pick(m)} aria-current={running ? "true" : undefined}>
                  <span>
                    <div className="n">{m.name}</div>
                    <div className="d">{rest}</div>
                    {m.vision === true ? <div className="d">Reads images locally</div> : null}
                  </span>
                  <span className={running ? "r on" : "r"}>
                    {running ? W3.SWITCHER_CURRENT : m.sizeBytes !== null ? formatBytes(m.sizeBytes) : ""}
                  </span>
                </button>
              );
            })}
            {online ? (
              <div className="more">
                <button className="link" onClick={browseModels}>
                  {W3.SWITCHER_MORE}
                </button>
              </div>
            ) : (
              <p className="quiet">{W3.NEW05}</p>
            )}
          </FocusedDialog>
        </>
      ) : null}
    </div>
  );
}

export type { ChatT };
