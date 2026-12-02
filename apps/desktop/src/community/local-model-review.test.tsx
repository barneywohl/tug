// @vitest-environment jsdom
import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import App from "../App";
import { openedFilesApi, type CheckedFile, type OpenedFileInfo } from "../lib/open-file";

vi.mock("../lib/tauri", () => ({ isTauri: true, getLaunchContext: async () => ({ osFamily: "linux" }) }));
vi.mock("../w3w4/Surfaces", () => ({ W3W4Surface: ({ surface }: { surface: string }) => <p>{surface} surface</p> }));
vi.mock("../lib/open-file", async (load) => ({
  ...await load<typeof import("../lib/open-file")>(),
  openedFilesApi: {
    onOpened: vi.fn(), drain: vi.fn(), info: vi.fn(), onProgress: vi.fn(), checkLocal: vi.fn(),
    check: vi.fn(), lookup: vi.fn(),
    cancel: vi.fn(), import: vi.fn(),
  },
}));

const path = "/fixture/model.gguf";
const otherPath = "/fixture/second.gguf";
const info: OpenedFileInfo = {
  path, name: "model.gguf", folder: "/fixture", sizeBytes: 200_000_000,
  fit: { class: "fits", needsBytes: 334_000_000, machineBytes: 16_000_000_000 }, valid: true, libraryModelId: null,
};
const result: CheckedFile = { file: info, sha256: "a".repeat(64), catalogMatch: { kind: "none", reason: "localOnly" } };
const subscriptions = new Set<() => void>();
let queue: string[];

beforeEach(() => {
  window.location.hash = "/app/chat";
  vi.spyOn(window.navigator, "onLine", "get").mockReturnValue(true);
  queue = [];
  vi.mocked(openedFilesApi.onOpened).mockImplementation(async callback => {
    subscriptions.add(callback);
    return () => { subscriptions.delete(callback); };
  });
  vi.mocked(openedFilesApi.drain).mockImplementation(async () => queue.splice(0));
  vi.mocked(openedFilesApi.info).mockImplementation(async file => ({ ...info, path: file, name: file.split("/").pop() ?? "" }));
  vi.mocked(openedFilesApi.onProgress).mockResolvedValue(() => {});
  vi.mocked(openedFilesApi.checkLocal).mockImplementation(async file => ({ ...result, file: await openedFilesApi.info(file) }));
  vi.mocked(openedFilesApi.cancel).mockResolvedValue();
  vi.mocked(openedFilesApi.import).mockResolvedValue({ modelId: "local-model", alreadyPresent: false });
});

afterEach(() => {
  cleanup();
  expect(subscriptions.size).toBe(0);
  expect(openedFilesApi.check).not.toHaveBeenCalled();
  expect(openedFilesApi.lookup).not.toHaveBeenCalled();
  vi.restoreAllMocks();
  vi.resetAllMocks();
});

async function importButton() {
  const button = await screen.findByRole<HTMLButtonElement>("button", { name: "Import model" });
  await waitFor(() => expect(button.disabled).toBe(false));
  return button;
}

it("checks a startup selection and imports only after a click, then opens Library", async () => {
  queue.push(path);
  render(<StrictMode><App /></StrictMode>);
  const button = await importButton();
  expect(navigator.onLine).toBe(true);
  expect(openedFilesApi.checkLocal).toHaveBeenCalledExactlyOnceWith(path);
  expect(openedFilesApi.import).not.toHaveBeenCalled();
  expect(screen.getByText(result.sha256)).toBeTruthy();
  fireEvent.click(button);
  expect(await screen.findByText("library surface")).toBeTruthy();
  expect(openedFilesApi.import).toHaveBeenCalledExactlyOnceWith(path, false);
});

it("drains runtime chooser events, deduplicates paths and allows the next selection", async () => {
  render(<App />);
  await screen.findByText("chat surface");
  await act(async () => {
    queue.push(path, path, otherPath);
    for (const callback of subscriptions) callback();
  });
  expect(await screen.findAllByRole("option")).toHaveLength(2);
  fireEvent.change(screen.getByRole("combobox", { name: "Opened files" }), { target: { value: otherPath } });
  fireEvent.click(await importButton());
  await waitFor(() => expect(openedFilesApi.import).toHaveBeenCalledExactlyOnceWith(otherPath, false));
  expect(await screen.findByRole("heading", { name: "model.gguf" })).toBeTruthy();
});

it("refuses invalid input before checking or importing and keeps Library accessible", async () => {
  vi.mocked(openedFilesApi.info).mockResolvedValue({ ...info, valid: false });
  queue.push(path);
  render(<App />);
  expect((await screen.findByRole("alert")).textContent).toBe("This file isn’t a GGUF model.");
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Import model" }).disabled).toBe(true);
  expect(openedFilesApi.checkLocal).not.toHaveBeenCalled();
  expect(openedFilesApi.import).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Library" }));
  expect(await screen.findByText("library surface")).toBeTruthy();
});

it("cancels an in-flight check on the canonical file when the review closes", async () => {
  const canonicalPath = "/fixture/canonical.gguf";
  vi.mocked(openedFilesApi.info).mockResolvedValue({ ...info, path: canonicalPath });
  let finish!: (file: CheckedFile) => void;
  vi.mocked(openedFilesApi.checkLocal).mockImplementation(() => new Promise(resolve => { finish = resolve; }));
  queue.push(path);
  render(<App />);
  await waitFor(() => expect(openedFilesApi.checkLocal).toHaveBeenCalledWith(canonicalPath));
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(openedFilesApi.cancel).toHaveBeenCalledExactlyOnceWith(canonicalPath);
  await act(async () => finish(result));
  expect(screen.queryByRole("button", { name: "Import model" })).toBeNull();
  expect(openedFilesApi.import).not.toHaveBeenCalled();
});
