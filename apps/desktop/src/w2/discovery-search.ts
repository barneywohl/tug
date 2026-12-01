import { api, type Program } from "../lib/bridge";
import { isStarterChat, nonChatModel } from "../lib/chat-model";
import { fitOf } from "../lib/fit";
import type { ChatTarget } from "../w1/ChatHandoff";
import { QWEN3_1_7B } from "../home/bundled-models";

export const SMALL_DOWNLOAD_BYTES = 2_000_000_000;
/** Discover, Open and first run recommend the same pinned starter. */
export const RECOMMENDED_CHAT_REPO = QWEN3_1_7B.repo;

export function smallChatIntent(query: string): boolean {
  return /\b(?:small|tiny|lightweight)\b/i.test(query) && /\b(?:chat|chatbot|chatting)\b/i.test(query);
}

/** A model that writes chat replies (text generation), whatever its name. Speech, embedding and OCR models are not. */
export function chatTask(p: Program): boolean {
  return !nonChatModel(p) && /^(?:text-generation|conversational|text2text-generation|image-text-to-text|vision)$/i.test(p.task ?? "");
}

/** The instruct/chat name rule (fable-app-walk P1-3, same words as isStarterChat). */
const CHAT_NAME = /(?:instruct|chat|(?:^|[-_.])it(?:$|[-_.])|^Qwen3-[\d.]+B(?:-GGUF)?$)/i;
const NOT_CHAT_NAME = /(?:^|[-_.])(?:base|embedding|embed|reranker)(?:$|[-_.])/i;

/** Chat models filter (fable-app-deep-eval 7): a chat pipeline tag OR an instruct/chat name, never a speech,
 * image, embedding or base model. Not the serve-checked starter flag: that one is for "Download and chat". */
export function chatCapable(p: Program): boolean {
  if (nonChatModel(p)) return false;
  const name = (p.repo || p.name).split("/").pop() || "";
  return !NOT_CHAT_NAME.test(name) && (chatTask(p) || CHAT_NAME.test(name));
}

/** Can run here: chats and is not too big for this computer. */
export function runsHere(p: Program): boolean {
  return chatCapable(p) && !["tooBig", "cluster"].includes(fitOf(p).class);
}

/** The default "Ready to download" list (fable-app-deep-eval 6): models that chat and fit this computer, best first.
 * The rest (image input, too big, another task) stay under All models with their reason. */
export function defaultDiscoveryPrograms(programs: Program[]): Program[] {
  const rank = (p: Program) => (p.repo === RECOMMENDED_CHAT_REPO ? 4 : 0) + (isStarterChat(p) ? 2 : 0) + (fitOf(p).class === "fits" ? 1 : 0);
  return programs.map((p, i) => ({ p, i })).filter(({ p }) => runsHere(p))
    .sort((a, b) => rank(b.p) - rank(a.p) || a.i - b.i).map(x => x.p);
}

/** Intent is capability plus size; a matching name alone is insufficient.
 * "Small downloads" means small chat models unless "All models" is on (fable-app-walk P1-3). */
export function filterDiscoveryPrograms(programs: Program[], filters: { chat: boolean; small: boolean; fits: boolean; all?: boolean }): Program[] {
  const shown = programs.filter(p => (!filters.chat || chatCapable(p))
    && (!filters.small || (Number.isFinite(p.fileSizeBytes) && p.fileSizeBytes! > 0 && p.fileSizeBytes! < SMALL_DOWNLOAD_BYTES && (filters.all || chatCapable(p))))
    && (!filters.fits || fitOf(p).class === "fits"));
  if (!filters.chat && !filters.small) return shown;
  return shown.sort((a, b) => Number(b.repo === RECOMMENDED_CHAT_REPO) - Number(a.repo === RECOMMENDED_CHAT_REPO)
      || Number(isStarterChat(b)) - Number(isStarterChat(a))
      || (a.fileSizeBytes ?? Infinity) - (b.fileSizeBytes ?? Infinity));
}

export function discoveryPurpose(program: Program): string {
  const unsupported = nonChatModel(program);
  return unsupported ? unsupported.kind === "embedding" ? "For text search and similarity, not chat replies." : unsupported.limitation
    : isStarterChat(program) ? "Chat candidate. File support is checked in Open." : "Chat support has not been checked.";
}

/** A recommendation is navigation; the fresh exact-file planner still decides.
 * It is the same pinned file first run downloads, never a second starter pick. */
export async function recommendedChatTarget(): Promise<ChatTarget> {
  const model = QWEN3_1_7B.id;
  const check = await api.serveCheck(model, () => {});
  if (check.program?.repo !== QWEN3_1_7B.repo || check.artifactId !== model || !check.downloadReady) throw new Error("starter_unavailable");
  const file = check.files.find(file => file.path === QWEN3_1_7B.file && file.sizeBytes === QWEN3_1_7B.sizeBytes);
  if (!file || (file.sha256 && file.sha256 !== QWEN3_1_7B.sha256)) throw new Error("small_starter_file_unavailable");
  return { model, repo: QWEN3_1_7B.repo, file: QWEN3_1_7B.file, sizeBytes: file.sizeBytes, sha256: QWEN3_1_7B.sha256 };
}

/** Who uploaded this copy: the owner in the repo that downloads, never a display name. */
export function uploaderOf(p: Pick<Program, "repo" | "owner">): string {
  return p.repo.split("/")[0] || p.owner || "";
}

/** Model makers whose own uploads carry another word than their account name. */
const MAKER_WORD: Record<string, string> = { "meta-llama": "llama", google: "gemma", microsoft: "phi", mistralai: "mistral", "ibm-granite": "granite", "deepseek-ai": "deepseek", liquidai: "lfm" };
const squash = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");

/** The model maker's own upload ("Qwen/Qwen3-0.6B-GGUF"), not a copy by someone else. */
export function officialUpload(p: Pick<Program, "repo" | "owner">): boolean {
  const owner = uploaderOf(p).toLowerCase();
  const name = squash(p.repo.split("/").pop() ?? "");
  const word = squash(MAKER_WORD[owner] ?? owner);
  return word.length >= 3 && name.startsWith(word);
}

export function uploaderLine(p: Pick<Program, "repo" | "owner">): string {
  return `Uploaded by ${uploaderOf(p)}${officialUpload(p) ? " (official)" : ""}`;
}

/** One card per model (fable-app-walk P2-13): same-name uploads collapse. The maker's own checked copy leads,
 * then a checked chat copy, then the list's order. The other uploads stay one click away on the card. */
export function groupDiscoveryPrograms(programs: Program[], checked: (p: Program) => boolean): { lead: Program; others: Program[] }[] {
  const groups = new Map<string, Program[]>();
  for (const p of programs) {
    const key = squash(p.name || p.repo.split("/").pop() || p.id);
    const list = groups.get(key);
    if (list) list.push(p); else groups.set(key, [p]);
  }
  const rank = (p: Program) => (checked(p) ? 2 : 0) + (officialUpload(p) ? 1 : 0) + (p.repo === RECOMMENDED_CHAT_REPO ? 4 : 0);
  return [...groups.values()].map(list => {
    const sorted = list.map((p, i) => ({ p, i })).sort((a, b) => rank(b.p) - rank(a.p) || a.i - b.i).map(x => x.p);
    return { lead: sorted[0], others: sorted.slice(1) };
  });
}
