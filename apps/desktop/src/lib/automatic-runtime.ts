import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { isTauri } from './tauri';
import type { DesktopRunPlanResult } from './desktop-run-capability';
import { qualifiedTextChatProof } from './qualified-text-chat';

export type RuntimeChoice = { runtime: 'mlx' | 'gguf'; explanation: string; key?: string; modelId?: string; repo?: string; sizeBytes?: number; sha256?: string;
  authority?: { kind: 'compiled-physical-qualification'; public: true; pairedRepo: string };
  plan?: DesktopRunPlanResult;
  textChatProof?: { repo: string; file: string; sha256: string; sizeBytes: number } | null;
  fit?: { class: 'fits' | 'tight' | 'tooBig' | 'unknown'; needsBytes: number | null; machineBytes: number } };
export type MlxProgress = { key?: string; phase?: 'runtime' | 'model'; state: 'getting' | 'checking' | 'ready'; bytesDone: number; bytesTotal: number; libraryModelId?: string };
function closedSource(plan: Record<string, any>): boolean {
  return [plan,plan.artifact,plan.serve].some(p => p?.executionPolicy === 'blocked' || p?.authorityMode === 'private-download-only'
    || [p?.stale,p?.degraded,p?.partial,p?.unconfirmed].includes(true));
}
export function publicChatSource(plan: Record<string, any>, repo: string): boolean {
  const task = plan.artifact?.task;
  const compatible = task ? ['text-generation','text2text-generation','image-text-to-text'].includes(task)
    : !['embedding','diffusion','audio'].includes(plan.artifact?.type);
  return !closedSource(plan) && compatible && plan.artifact?.repo === repo && plan.artifact?.visibility === 'public';
}
/** This plan authorizes only the native pinned MLX closure. GGUF mirror
 * readiness does not describe whether that separately verified snapshot exists. */
export function nativeMlxPlan(choice: RuntimeChoice | null): DesktopRunPlanResult | null {
  const selection = choice?.plan?.selection;
  const runtime = selection?.runtime as {id?: string} | undefined;
  const fit = selection?.fit as {class?: string} | undefined;
  if (choice?.runtime !== 'mlx' || choice.authority?.kind !== 'compiled-physical-qualification' || choice.authority.public !== true
    || !choice.key || !choice.modelId || !choice.repo || !/^[a-f0-9]{64}$/.test(choice.sha256 ?? '')
    || choice.plan?.status !== 'ready_to_download' || runtime?.id !== 'mlx-lm'
    || selection?.artifactId !== choice.modelId || selection.repo !== choice.repo || selection.sha256 !== choice.sha256
    || selection.sizeBytes !== choice.sizeBytes || fit?.class !== 'fits' || selection.contextTokens !== 4096
    || !/^[a-f0-9]{40}$/.test(String(selection.revision ?? '')) || !String(selection.path ?? '').endsWith('.safetensors')) return null;
  return choice.plan;
}
/** MLX is Mac-only: Windows and Linux never show MLX/GGUF runtime notes. */
export function runtimeNoteVisible(os: string | null | undefined): boolean {
  return os !== 'windows' && os !== 'linux';
}
export function bindRuntimeChoice(choice: RuntimeChoice, plan: Record<string, any>, repo: string): RuntimeChoice {
  const proof = choice.textChatProof;
  const blocked = closedSource(plan);
  if (choice.runtime === 'mlx') {
    if (publicChatSource(plan,repo) && (choice.authority?.pairedRepo === repo || choice.repo === repo) && nativeMlxPlan(choice)) return choice;
    return { runtime:'gguf',explanation:'GGUF: a matching qualified public MLX snapshot is not available for this selection.' };
  }
  const peers = Array.isArray(plan.files) ? plan.files.filter((f: any) => f?.path === proof?.file) : [];
  const matches = !blocked && plan.artifact?.repo === repo && proof?.repo === repo
    && peers.length === 1 && typeof peers[0]?.sha256 === 'string' && peers[0].sha256.toLowerCase() === proof.sha256
      && peers[0].sizeBytes === proof.sizeBytes;
  if (matches) return choice;
  return { runtime: 'gguf', explanation: choice.explanation };
}
/** Image/text checkpoints may have a qualified text-only lane. This local
 * projection retains authority/readiness and never changes catalog metadata. */
export function textChatPlan(plan: Record<string, any>, choice: RuntimeChoice | null): Record<string, any> {
  if (nativeMlxPlan(choice) && bindRuntimeChoice(choice!,plan,plan.artifact?.repo).runtime === 'mlx') {
    return { ...plan, artifact: { ...plan.artifact, task:'text-generation' } };
  }
  const pinned = qualifiedTextChatProof(plan);
  const gguf = pinned ? { runtime: 'gguf' as const, explanation: '', textChatProof: pinned } : choice;
  const task = plan.artifact?.task || plan.artifact?.type;
  if (!['image-text-to-text', 'vision'].includes(task) || !gguf?.textChatProof
    || !bindRuntimeChoice(gguf,plan,plan.artifact.repo).textChatProof) return plan;
  return { ...plan, artifact: { ...plan.artifact, task: 'text-generation' },
    // A built-in receipt qualifies one weight, never an untested sibling quant.
    files: pinned ? plan.files.filter((file: any) => file.path === pinned.file) : plan.files };
}
export async function automaticRuntime(repo: string, plan?: Record<string, unknown>): Promise<RuntimeChoice> {
  let choice = !isTauri ? { runtime: 'gguf' as const, explanation: 'GGUF: MLX needs a qualified desktop runtime.' }
    : await invoke<RuntimeChoice>('desktop_automatic_model', { repo }).catch((): RuntimeChoice => ({ runtime: 'gguf', explanation: 'GGUF: MLX qualification could not be checked.' }));
  const proof = plan && qualifiedTextChatProof(plan);
  if (choice.runtime === 'gguf' && proof) choice = { ...choice, textChatProof: proof };
  return plan ? bindRuntimeChoice(choice,plan,repo) : choice;
}
function mapMlxProgress(payload: Record<string, unknown>, key: string): MlxProgress | null {
  if (payload.phase === 'runtime') {
    return {
      phase: 'runtime',
      state: payload.state as MlxProgress['state'],
      bytesDone: Number(payload.bytesDone ?? 0),
      bytesTotal: Number(payload.bytesTotal ?? 0),
    };
  }
  if (payload.key !== key) return null;
  return {
    key,
    phase: 'model',
    state: payload.state as MlxProgress['state'],
    bytesDone: Number(payload.bytesDone ?? 0),
    bytesTotal: Number(payload.bytesTotal ?? 0),
    libraryModelId: typeof payload.libraryModelId === 'string' ? payload.libraryModelId : undefined,
  };
}

export async function prepareMlx(key: string, progress: (value: MlxProgress) => void): Promise<string> {
  const onEvent = (payload: Record<string, unknown>) => {
    const mapped = mapMlxProgress(payload, key);
    if (mapped) progress(mapped);
  };
  const unModel = await listen<Record<string, unknown>>('mlx://download', event => { onEvent(event.payload); });
  const unRuntime = await listen<Record<string, unknown>>('mlx://runtime', event => { onEvent(event.payload); });
  try { return await invoke<string>('desktop_mlx_prepare', { key }); }
  finally { unModel(); unRuntime(); }
}
export async function cancelMlx(): Promise<void> {
  if (isTauri) await invoke('desktop_mlx_cancel_prepare');
}
