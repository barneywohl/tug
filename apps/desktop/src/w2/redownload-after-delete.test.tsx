// @vitest-environment jsdom
// D-redownload (Tug 0.2.116): after a model is deleted (Stop and delete or
// Delete forever), Discover and the model page must stop calling it downloaded,
// and "Download it again anyway" must start a download when the user clicks.
import { createElement } from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { api, parseBrowserCatalog, parseBrowserPlan, type Job } from "../lib/bridge";
import { api as libraryApi, type LibraryView, type ModelRow } from "../lib/api";
import { RunAnythingDiscover } from "./RunAnythingDiscover";
import { QWEN3_1_7B } from "../home/bundled-models";
import { currentJobFor } from "./DiscoverSurface";
import { Detail } from "./Detail";

const memory = 16 * 1024 ** 3;
const SHA = "a".repeat(64);
afterEach(() => { cleanup(); vi.restoreAllMocks(); sessionStorage.clear(); window.localStorage.clear(); });

const readyJob = (over: Partial<Job> = {}): Job => ({
  id: "dl-old", programId: "deleted-model", name: "Owner Chat", fileName: "m.gguf", url: "https://example.test/m.gguf",
  expectedSha256: SHA, state: "ready", bytesDone: 484_000_000, bytesTotal: 484_000_000, speedBps: 0, etaSeconds: null,
  strikes: 0, checkProgress: 1, libraryModelId: "lib-gone", managed: true,
  check: { verdict: "matched", actualSha256: SHA, expectedSha256: SHA, bytesHashed: 484_000_000, checkedAt: "2026-11-28T00:00:00Z" },
  updatedAt: "2026-11-28T00:00:00Z", createdAt: "2026-11-28T00:00:00Z",
  ...over,
} as unknown as Job);
const row = (id: string): ModelRow => ({ id, name: "Owner Chat", path: "/models/m.gguf", addedAt: "", checked: true, appManaged: true, purpose: "" });
const libraryView = (models: ModelRow[]) => ({ models, answers: [], deleted: [], usedBytes: 0, totalBytes: 0, availableBytes: 0, machineBytes: memory, bytesOnDisk: 0 } as unknown as LibraryView);

it("a finished download whose Library row is gone is not the model's current download", () => {
  const program = { id: "deleted-model" } as Parameters<typeof currentJobFor>[0];
  const job = readyJob();
  expect(currentJobFor(program, [job], [])).toBeNull();
  expect(currentJobFor(program, [job], [row("lib-gone")])).toBe(job);
  // Before the Library answers, nothing is decided yet: keep the record.
  expect(currentJobFor(program, [job], null)).toBe(job);
  // An unfinished download has no Library row yet and stays visible.
  const getting = readyJob({ state: "getting", libraryModelId: undefined, check: undefined });
  expect(currentJobFor(program, [getting], [])).toBe(getting);
});

it("Discover stops saying Download complete after the model is deleted", async () => {
  const rows = parseBrowserCatalog({ rows: [{ id: "deleted-model", repo: "Owner/Chat-GGUF", task: "text-generation", readiness: "ready", sampleFiles: [{ path: "m.gguf", format: "gguf", sizeBytes: 484_000_000 }] }] }, null, memory).programs;
  vi.spyOn(api, "catalogPage").mockResolvedValue({ rows, total: 1 });
  vi.spyOn(api.downloads, "list").mockResolvedValue([readyJob()]);
  vi.spyOn(libraryApi, "libraryGet").mockResolvedValue(libraryView([]));
  render(createElement(RunAnythingDiscover, { onOpen: vi.fn(), onDetails: vi.fn() }));
  const card = await waitFor(() => { const c = document.querySelector('[data-model-id="deleted-model"]'); if (!c) throw new Error("no card"); return c; });
  await waitFor(() => expect(libraryApi.libraryGet).toHaveBeenCalled());
  await waitFor(() => expect(card.textContent).toContain("Not downloaded"));
  expect(card.textContent).not.toContain("Download complete");
});

it("Download it again anyway starts a download when clicked, and not before", async () => {
  const check = parseBrowserPlan({ artifactId: "deleted-model", artifact: { id: "deleted-model", repo: "Owner/Chat-GGUF", type: "llm", task: "text-generation" }, serve: { downloadReady: true },
    files: [{ path: "m.gguf", format: "gguf", sizeBytes: 484_000_000, sha256: SHA, downloadUrl: "https://example.test/m.gguf" }] }, memory);
  vi.spyOn(api, "diskPreflight").mockResolvedValue({ ok: true } as Awaited<ReturnType<typeof api.diskPreflight>>);
  const fresh = readyJob({ id: "dl-new", state: "connecting", check: undefined, libraryModelId: undefined });
  const start = vi.spyOn(api.downloads, "start").mockResolvedValue(fresh);
  const started = vi.fn();
  render(createElement(Detail, { program: check.program!, programs: [], machineBytes: memory, os: "linux", existingJob: readyJob(), libraryModelId: "lib-gone",
    onBack: vi.fn(), onSeeFits: vi.fn(), onCheckMachine: vi.fn(), onStartChatting: vi.fn(), onDownloadStarted: started, onOpenRail: vi.fn(),
    fixture: { serve: { kind: "answered", check } } }));
  expect(start).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Download it again anyway" }));
  await waitFor(() => expect(start).toHaveBeenCalledTimes(1));
  expect(start).toHaveBeenCalledWith(expect.objectContaining({ programId: "deleted-model", fileName: "m.gguf", expectedSha256: SHA }));
  await waitFor(() => expect(started).toHaveBeenCalledWith(fresh));
});

it.each([true, false])("Discover restores the exact trash row and reports whether its file is on disk (%s)", async available => {
  const rows = parseBrowserCatalog({ rows: [
    { id: "deleted-model", repo: "Owner/Chat-GGUF", task: "text-generation", readiness: "ready",
      sampleFiles: [{ path: "m.gguf", format: "gguf", sizeBytes: 484_000_000, sha256: SHA }] },
    { id: "unknown-model", repo: "Fixture/Unknown-GGUF", task: "text-generation", readiness: "unknown",
      sampleFiles: [{ path: "x-q4_k_m.gguf", format: "gguf" }] },
  ] }, null, memory).programs;
  vi.spyOn(api, "catalogPage").mockResolvedValue({ rows, total: 2 });
  vi.spyOn(api.downloads, "list").mockResolvedValue([readyJob()]);
  const trash = row("lib-gone");
  vi.spyOn(libraryApi, "libraryGet").mockResolvedValue({ ...libraryView([]), deleted: [{ kind: "model", item: trash, deletedAt: "" }] });
  const restore = vi.spyOn(libraryApi, "libraryPutBack").mockResolvedValue(libraryView([{ ...trash,
    sizeBytes: available ? 484_000_000 : null, fit: rows[0].fit
  } as LibraryView["models"][number]]));
  render(<RunAnythingDiscover onOpen={vi.fn()} onDetails={vi.fn()} />);
  const restoreButton = await screen.findByRole("button", { name: "Put back" });
  expect(restoreButton.closest("article")?.textContent).toContain("In Recently deleted");
  const unknown = document.querySelector<HTMLElement>('[data-model-id="unknown-model"]')!;
  expect(within(unknown).getByTestId("plain-file-line").textContent).toContain("Size unknown");
  expect(within(unknown).getByText("Fit unknown")).toBeTruthy();
  expect(within(unknown).queryByRole("button", { name: "Put back" })).toBeNull();
  fireEvent.click(restoreButton);
  await waitFor(() => expect(restore).toHaveBeenCalledExactlyOnceWith("lib-gone"));
  await screen.findByText(available ? /its file is on disk/ : /file is unavailable or couldn’t be measured/);
  const eligible = document.querySelector<HTMLElement>('[data-model-id="deleted-model"]')!;
  expect(within(eligible).getByText(available ? "Downloaded" : "Not downloaded")).toBeTruthy();
  expect(within(eligible).queryByRole("button", { name: "Put back" })).toBeNull();
});

it("an installed sibling quantization cannot hide an exact bundled file in Recently deleted", async () => {
  const pin = QWEN3_1_7B;
  const sibling = { ...row("sibling"), name: pin.repo, path: "/models/Qwen3-1.7B-Q8_0.gguf", sizeBytes: 2e9, sha256: SHA };
  const pinned = { ...row("pinned"), name: pin.repo, path: `/models/${pin.file}`, sha256: pin.sha256 };
  vi.spyOn(api, "catalogPage").mockResolvedValue({ rows: [], total: 0 });
  vi.spyOn(api.downloads, "list").mockResolvedValue([]);
  vi.spyOn(libraryApi, "libraryGet").mockResolvedValue({ ...libraryView([sibling]), deleted: [{ kind: "model", item: pinned, deletedAt: "" }] });
  render(<RunAnythingDiscover home onOpen={vi.fn()} onDetails={vi.fn()} />);
  fireEvent(window, new Event("hb:discover-show-list"));
  const card = await waitFor(() => {
    const row = document.querySelector<HTMLElement>(`[data-model-id="${pin.id}"]`);
    if (!row) throw new Error("Missing pinned starter card");
    return row;
  });
  expect(await within(card).findByRole("button", { name: "Put back" })).toBeTruthy();
  expect(within(card).getByText("In Recently deleted")).toBeTruthy();
  expect(within(card).queryByText("Downloaded")).toBeNull();
});
