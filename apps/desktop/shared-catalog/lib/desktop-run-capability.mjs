// Native-backed desktop chat confirmation: project a real download-plan document,
// attach measured runtime capabilities and fit.rs rows, then run planDesktopChatRun.
import manifest from './llama-cpp-chat-architectures.json' with { type: 'json' };
import { planDesktopChatRun } from './desktop-run-plan.mjs';
import { LLAMA_CPP_TESTED_BUILD_LABEL } from './llama-cpp-run-spec.mjs';

export const DESKTOP_ENGINE_CONTEXT_TOKENS = 4096;

const digest = value => typeof value === 'string' && /^[a-f0-9]{64}$/i.test(value) ? value.toLowerCase() : null;

/** Pinned llama.cpp adapter the embedded engine reports when llama-engine is on. */
export function browserPreviewRuntime({ available = true } = {}) {
  return {
    id: manifest.runtimeId,
    version: manifest.bindingVersion,
    available,
    chatArchitectures: [...manifest.chatArchitectures],
  };
}

/** Map a native or preview fit class into the planner's lowercase enum. */
export function fitClassForPlanner(className) {
  const raw = String(className ?? '');
  if (raw === 'fits' || raw === 'tight' || raw === 'tooBig' || raw === 'unknown') return raw;
  if (raw === 'Fits') return 'fits';
  if (raw === 'Tight') return 'tight';
  if (raw === 'TooBig') return 'tooBig';
  return 'unknown';
}

/** Mirror fit.rs for browser preview and unit tests (not product truth in the app). */
export function previewFitForSize(sizeBytes, machineBytes) {
  const size = Number.isSafeInteger(sizeBytes) && sizeBytes > 0 ? sizeBytes : null;
  if (!size || !Number.isSafeInteger(machineBytes) || machineBytes <= 0) {
    return { class: 'unknown', needsBytes: null, machineBytes: machineBytes || 0 };
  }
  const needsBytes = Math.ceil((size * 5) / 3);
  const className = size * 5 <= machineBytes * 3 ? 'fits' : 'tooBig';
  return { class: className, needsBytes, machineBytes };
}

/**
 * Build hash-bound fit rows for every GGUF weight in a download plan. Each row
 * binds path, sha256, sizeBytes and contextTokens so stale cache cannot arm.
 */
export function fitRowsForDownloadPlan(downloadPlan, { machineBytes, contextTokens = DESKTOP_ENGINE_CONTEXT_TOKENS, fitsByPath = null } = {}) {
  const files = Array.isArray(downloadPlan?.files) ? downloadPlan.files : [];
  return files
    .filter(file => file && typeof file.path === 'string' && String(file.format).toLowerCase() === 'gguf')
    .map(file => {
      const native = fitsByPath?.[file.path];
      const fit = native ?? previewFitForSize(file.sizeBytes, machineBytes);
      const plannerClass = fitClassForPlanner(fit.class);
      const needsBytes = Number.isSafeInteger(fit.needsBytes) && fit.needsBytes > 0
        ? fit.needsBytes
        : plannerClass === 'unknown' ? null : Math.ceil((file.sizeBytes * 5) / 3);
      return {
        path: file.path,
        sha256: digest(file.sha256),
        sizeBytes: file.sizeBytes,
        contextTokens,
        fit: {
          class: plannerClass,
          needsBytes: needsBytes ?? 0,
          machineBytes: fit.machineBytes ?? machineBytes,
        },
      };
    })
    .filter(row => row.sha256);
}

/**
 * Pass through the server download-plan fields the planner reads. Does not mint
 * chatContract, hashes, URLs or serve authority.
 */
export function projectDownloadPlanDocument(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const artifact = raw.artifact && typeof raw.artifact === 'object' ? raw.artifact : {};
  const serve = raw.serve && typeof raw.serve === 'object' ? raw.serve : {};
  const files = Array.isArray(raw.files) ? raw.files.map(file => structuredClone(file)) : null;
  if (!files) return null;
  return {
    schemaVersion: raw.schemaVersion,
    artifactId: raw.artifactId,
    artifact: structuredClone(artifact),
    serve: structuredClone(serve),
    files,
    ...(raw.stale ? { stale: true } : {}),
    ...(raw.degraded ? { degraded: true } : {}),
    ...(raw.partial ? { partial: true } : {}),
    ...(raw.unconfirmed ? { unconfirmed: true } : {}),
    ...(raw.executionPolicy ? { executionPolicy: raw.executionPolicy } : {}),
    ...(raw.authorityMode ? { authorityMode: raw.authorityMode } : {}),
  };
}

export function mapNativeInstalledRuntime(native) {
  if (!native || typeof native !== 'object') return null;
  const chatArchitectures = Array.isArray(native.chatArchitectures) ? native.chatArchitectures.map(String) : [];
  return {
    id: String(native.id ?? ''),
    version: String(native.version ?? ''),
    available: native.available === true,
    chatArchitectures,
  };
}

/**
 * Native-backed confirmation projection. Requires a fresh download-plan document
 * (with per-file run.chatContract when present), measured runtime capabilities,
 * and fit rows bound to the same context and file identity.
 */
export function planDesktopChatConfirmation({
  downloadPlan,
  installedRuntime,
  machineBytes,
  fitsByPath = null,
  target = null,
  contextTokens = DESKTOP_ENGINE_CONTEXT_TOKENS,
} = {}) {
  const plan = projectDownloadPlanDocument(downloadPlan);
  const runtime = mapNativeInstalledRuntime(installedRuntime) ?? mapNativeInstalledRuntime(browserPreviewRuntime({ available: false }));
  const fits = fitRowsForDownloadPlan(plan, { machineBytes, contextTokens, fitsByPath });
  return planDesktopChatRun({ downloadPlan: plan, runtime, fits, target, contextTokens });
}

/** Short user-facing line for confirmation/refusal surfaces (flagged UI only). */
export function desktopRunConfirmationLine(result) {
  if (!result || typeof result !== 'object') return 'Chat support has not been checked for this file.';
  switch (result.status) {
    case 'ready_to_download':
      return 'This file is a chat candidate for this computer.';
    case 'too_big':
      return 'This model is too large for this computer at the selected settings.';
    case 'ready_across_computers':
      return 'This file may fit across your paired computers. Available memory and files will be checked before starting.';
    case 'unsupported':
      if (result.reason === 'task-not-chat') return 'This model is not supported for chat.';
      return 'This file needs a runtime the app does not support yet.';
    case 'unavailable':
      return 'This file cannot be downloaded right now.';
    case 'conflict':
      return 'This model changed since you chose it.';
    default:
      return 'Chat support has not been checked for this file.';
  }
}

export const PINNED_LLAMA_CPP_BUILD_LABEL = LLAMA_CPP_TESTED_BUILD_LABEL;
