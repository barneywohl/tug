import { afterEach, expect, it, vi } from "vitest";
import { api, parseBrowserCatalog, parseBrowserPlan } from "../lib/bridge";
import { QWEN3_1_7B as STARTER } from "../home/bundled-models";
import { discoveryPurpose, filterDiscoveryPrograms, recommendedChatTarget, RECOMMENDED_CHAT_REPO, smallChatIntent } from "./discovery-search";
const memory = 16 * 1024 ** 3;
const model = (id: string, repo: string, sizeBytes: number, task = "text-generation") => parseBrowserCatalog({ rows: [{ id, repo, name: repo.split('/')[1], task, readiness: 'ready', sampleFiles: [{ path: 'model.gguf', format: 'gguf', sizeBytes }] }] }, null, memory).programs[0];
afterEach(() => vi.restoreAllMocks());
it("small chat recognizes combined size and capability rather than the name Small", () => {
  expect(smallChatIntent("small chat")).toBe(true);
  expect(smallChatIntent("a lightweight chatbot")).toBe(true);
  expect(smallChatIntent("Mistral-Small")).toBe(false);
});
it("a small chat query leads with a real under-2 GB candidate and excludes embeddings and mT5", () => {
  const rows = [model('large', 'Owner/Mistral-Small-Chat-GGUF', 13_300_000_000), model('embedding', 'Owner/Small-Chat-Embedding', 211_000_000, 'feature-extraction'), model('mt5', 'mradermacher/cendol-mt5-small-chat-GGUF', 211_000_000, 'text2text-generation'), model('qwen', RECOMMENDED_CHAT_REPO, 1_120_000_000)];
  expect(filterDiscoveryPrograms(rows, { chat: true, small: true, fits: true }).map(p => p.id)).toEqual(['qwen']);
  expect(discoveryPurpose(rows[1])).toContain('not chat replies');
  expect(discoveryPurpose(rows[2])).toContain('cannot use for chat');
});
it("filters count the five rendered rows and use a strict decimal 2 GB boundary", () => {
  const rows = Array.from({length: 23}, (_, i) => model(String(i), `Owner/Chat-${i}-GGUF`, i < 5 ? 1_000_000_000 : 2_000_000_000));
  expect(filterDiscoveryPrograms(rows, { chat: true, small: true, fits: true })).toHaveLength(5);
});
it("the recommendation is the same pinned starter file first run uses", async () => {
  const resolve = vi.spyOn(api, 'resolveRepo');
  const check = parseBrowserPlan({artifactId: STARTER.id, artifact: {id: STARTER.id, repo: STARTER.repo}, serve: {downloadReady: true}, files: [
    {path: 'Qwen3-0.6B-Q8_0.gguf', format: 'gguf', sizeBytes: 300_000_000},
    {path: STARTER.file, format: 'gguf', sizeBytes: STARTER.sizeBytes, sha256: STARTER.sha256}]}, memory);
  const serve = vi.spyOn(api, 'serveCheck').mockResolvedValue(check);
  expect(RECOMMENDED_CHAT_REPO).toBe(STARTER.repo);
  expect(await recommendedChatTarget()).toEqual({model: STARTER.id, repo: STARTER.repo, file: STARTER.file, sizeBytes: STARTER.sizeBytes, sha256: STARTER.sha256});
  expect(serve.mock.calls[0][0]).toBe(STARTER.id);
  expect(resolve).not.toHaveBeenCalled();
});
it("the recommendation cannot silently choose an oversized, missing or changed starter file", async () => {
  vi.spyOn(api, 'serveCheck').mockResolvedValueOnce(parseBrowserPlan({artifactId:STARTER.id, artifact:{repo:STARTER.repo}, serve:{downloadReady:true}, files:[{path:'big.gguf', sizeBytes:2_000_000_000}]},memory))
    .mockResolvedValueOnce(parseBrowserPlan({artifactId:STARTER.id, artifact:{repo:STARTER.repo}, serve:{downloadReady:true}, files:[{path:STARTER.file, sizeBytes:STARTER.sizeBytes, sha256:'0'.repeat(64)}]},memory))
    .mockResolvedValueOnce(parseBrowserPlan({artifactId:STARTER.id, artifact:{repo:'Other/Qwen-GGUF'}, serve:{downloadReady:true}, files:[{path:STARTER.file, sizeBytes:STARTER.sizeBytes}]},memory));
  await expect(recommendedChatTarget()).rejects.toThrow('small_starter_file_unavailable');
  await expect(recommendedChatTarget()).rejects.toThrow('small_starter_file_unavailable');
  await expect(recommendedChatTarget()).rejects.toThrow('starter_unavailable');
});
it("an ordinary unfiltered search preserves catalog relevance", () => {
  const rows=[model('relevant','Owner/Large-Instruct-GGUF',5_000_000_000),model('tiny','Owner/Tiny-Instruct-GGUF',500_000_000)];
  expect(filterDiscoveryPrograms(rows,{chat:false,small:false,fits:false}).map(p=>p.id)).toEqual(['relevant','tiny']);
});

it("chat lists exclude unsupported speech models while the full catalog keeps them", () => {
  const rows = [model('chat', 'Owner/Chat-Instruct-GGUF', 500_000_000), model('speech', 'Owner/Speech-Chat-GGUF', 500_000_000, 'automatic-speech-recognition')];
  expect(filterDiscoveryPrograms(rows, { chat: true, small: false, fits: false }).map(p => p.id)).toEqual(['chat']);
  expect(filterDiscoveryPrograms(rows, { chat: false, small: false, fits: false })).toHaveLength(2);
});
