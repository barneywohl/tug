import { expect, it, vi } from "vitest";
import type { EngineStatus } from "../lib/api";
import { resumeChatEngine } from "./resumeChatEngine";

const model = { id: "m", name: "Library name" };
const ready: EngineStatus = { engine: "llama.cpp", state: "ready", modelId: "m", modelName: "Loaded model", device: "gpu", gpuExpected: true };

it("reattaches on repeated ready remounts without reloading the engine", async () => {
  const restoreReady = vi.fn();
  const load = vi.fn();
  const readStatus = vi.fn().mockResolvedValue(ready);
  const options = { readStatus, currentModel: () => model, isCurrent: () => true, restoreReady, load };
  await resumeChatEngine(options);
  await resumeChatEngine(options);
  expect(readStatus).toHaveBeenCalledTimes(2);
  expect(load).not.toHaveBeenCalled();
  expect(restoreReady).toHaveBeenCalledTimes(2);
  expect(restoreReady).toHaveBeenLastCalledWith({ id: "m", name: "Loaded model" }, "gpu", true);
});

it("keeps the load path for an idle engine or a different requested model", async () => {
  const restoreReady = vi.fn();
  const load = vi.fn();
  for (const status of [{ ...ready, state: "idle" as const, modelId: null }, { ...ready, modelId: "other" }]) {
    await resumeChatEngine({ readStatus: async () => status, currentModel: () => model, isCurrent: () => true, restoreReady, load });
  }
  expect(restoreReady).not.toHaveBeenCalled();
  expect(load).toHaveBeenCalledTimes(2);
  expect(load).toHaveBeenLastCalledWith(model);
});

it("does not apply a snapshot after unmount or a newer native engine event", async () => {
  const restoreReady = vi.fn();
  const load = vi.fn();
  let settle!: (status: EngineStatus) => void;
  let current = true;
  const pending = resumeChatEngine({ readStatus: () => new Promise<EngineStatus>((resolve) => { settle = resolve; }),
    currentModel: () => model, isCurrent: () => current, restoreReady, load });
  current = false;
  settle(ready);
  await pending;
  expect(restoreReady).not.toHaveBeenCalled();
  expect(load).not.toHaveBeenCalled();
});

it("uses the latest requested model after the native snapshot returns", async () => {
  const restoreReady = vi.fn();
  const load = vi.fn();
  let settle!: (status: EngineStatus) => void;
  let wanted = model;
  const pending = resumeChatEngine({ readStatus: () => new Promise<EngineStatus>((resolve) => { settle = resolve; }),
    currentModel: () => wanted, isCurrent: () => true, restoreReady, load });
  wanted = { id: "new", name: "New selection" };
  settle(ready);
  await pending;
  expect(restoreReady).not.toHaveBeenCalled();
  expect(load).toHaveBeenCalledWith(wanted);
});


it("lets an explicit placement policy replace a ready instance through the load path", async () => {
  const restoreReady = vi.fn(); const load = vi.fn(); const shouldReload = vi.fn().mockResolvedValue(true);
  await resumeChatEngine({readStatus: async () => ready, currentModel: () => model, isCurrent: () => true, shouldReload, restoreReady, load});
  expect(shouldReload).toHaveBeenCalledWith(model);
  expect(restoreReady).not.toHaveBeenCalled();
  expect(load).toHaveBeenCalledExactlyOnceWith(model);
});

it("rejects stale engine events and selections while awaiting a placement policy", async () => {
  for (const invalidate of ["engine", "selection"]) {
    const restoreReady = vi.fn(); const load = vi.fn();
    let finish!: (reload: boolean) => void;
    let entered!: () => void;
    const checkingPlacement = new Promise<void>(resolve => { entered = resolve; });
    let current = true; let selected = model;
    const pending = resumeChatEngine({readStatus: async () => ready, currentModel: () => selected, isCurrent: () => current,
      shouldReload: () => new Promise<boolean>(resolve => { finish = resolve; entered(); }), restoreReady, load});
    await checkingPlacement;
    if (invalidate === "engine") current = false;
    else selected = {id: "new-model", name: "New model"};
    finish(true); await pending;
    expect(restoreReady).not.toHaveBeenCalled();
    expect(load).not.toHaveBeenCalled();
  }
});

it("falls back to normal loading after a native status failure", async () => {
  const restoreReady = vi.fn();
  const load = vi.fn();
  await resumeChatEngine({
    readStatus: async () => { throw new Error("native status unavailable"); },
    currentModel: () => model, isCurrent: () => true, restoreReady, load,
  });
  expect(load).toHaveBeenCalledExactlyOnceWith(model);
  expect(restoreReady).not.toHaveBeenCalled();
});

it("ignores the ready snapshot with no active model and restores when placement allows it", async () => {
  const restoreReady = vi.fn();
  const load = vi.fn();
  const options = {readStatus: async () => ready, isCurrent: () => true, restoreReady, load};
  await resumeChatEngine({...options, currentModel: () => null});
  expect(restoreReady).not.toHaveBeenCalled();
  await resumeChatEngine({...options, currentModel: () => model, shouldReload: async () => false});
  expect(restoreReady).toHaveBeenCalledExactlyOnceWith({id: "m", name: "Loaded model"}, "gpu", true);
  expect(load).not.toHaveBeenCalled();
});
