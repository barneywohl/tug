import { expect, it } from "vitest";
import { isLibraryChatCandidate } from "./chat-model";
import { modelStatus } from "./simple-app";

const model = { path: "local.gguf", checked: true, fit: { class: "fits" as const, needsBytes: 1, machineBytes: 8 } };
it.each([null, 0])("does not offer a stale or empty file (%s bytes)", sizeBytes => {
  expect(isLibraryChatCandidate({ ...model, sizeBytes })).toBe(false);
  expect(isLibraryChatCandidate({ ...model, sizeBytes, chatCandidate: true })).toBe(false);
  for (const appManaged of [true, false]) {
    const row = { ...model, appManaged, sizeBytes };
    expect(modelStatus(row).word).toBe("Needs you");
    expect(modelStatus(row, { running: true }).word).toBe("Working");
  }
});
it("keeps chat candidates with positive or legacy omitted sizes", () => {
  expect(isLibraryChatCandidate(model)).toBe(true);
  expect(isLibraryChatCandidate({ ...model, sizeBytes: 1 })).toBe(true);
  expect(isLibraryChatCandidate({ ...model, sizeBytes: 1, chatCandidate: false })).toBe(false);
});
