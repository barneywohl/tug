import { QWEN3_0_6B, QWEN3_1_7B } from "./bundled-models";
import type { BundledModel } from './bundled-models';

/** Task receipts: default-model-capability-cx1, 16 Nov 2026.
 * These are exact-file qualifications, never a claim about a family name or
 * quantization we did not test. Priority orders task-qualified choices using the prior blind
 * quality ruling; speed and live native fit remain separate admission checks.
 */
export type ModelCapability = {
  sha256: string;
  file: string;
  sizeBytes: number;
  priority: number;
  /** A practical CPU/default tier, not a prohibition on an explicit native run. */
  minDefaultMemoryGiB?: number;
  /** Admission for Tug's current 4096-token engine. New 8192-token eval RAM is reported separately. */
  minAvailableGiB: number;
  /** Basic executable everyday outputs passed; this is separate from the supplied-engine tile. */
  everyday: boolean;
  brickBreaker: boolean;
  rawGame: boolean;
};

/** Exact TugHome tile request measured by this receipt. A starter pass does not
 * qualify arbitrary extensions that would make the builder switch to raw HTML. */
export const QUALIFIED_BRICK_BREAKER_TASK = 'Make a brick breaker game I can play here, with a paddle, a ball and five rows of bricks.';
export const isQualifiedBrickBreakerTask = (request: string) => request.trim().toLowerCase().replace(/[.!?]+$/, '') === QUALIFIED_BRICK_BREAKER_TASK.toLowerCase().replace(/[.!?]+$/, '');

// Populated only from completed, behaviorally graded remote receipts.
export const MODEL_CAPABILITIES: readonly ModelCapability[] = [
  { file: 'Qwen3.5-9B-Q5_K_M.gguf', sizeBytes: 6577841376,
    sha256: 'dc2a39aef291f91a9116ad214058da0d86eb648743a124bd8c333787c4b9c91c',
    priority: 50, minDefaultMemoryGiB: 21, minAvailableGiB: 10.5, everyday: true, brickBreaker: true, rawGame: false },
  { file: 'Qwen3-1.7B-Q4_K_M.gguf', sizeBytes: 1282439328,
    sha256: 'e0801cbda7e2f3fd00bea4d73b53b422b14b13aa130e778f6414b6b641920b7e',
    priority: 10, minAvailableGiB: 4.5, everyday: false, brickBreaker: true, rawGame: false },
  { file: 'gemma-4-E4B-it-Q4_K_M.gguf', sizeBytes: 4977171584,
    sha256: '85a896a047553e842f25297ee5b031d64ff30147d9c4af17b1e4b394cd1fab87',
    priority: 40, minAvailableGiB: 6.5, everyday: true, brickBreaker: true, rawGame: false },
  { file: 'Qwen2.5-Coder-7B-Instruct-Q4_K_M.gguf', sizeBytes: 4683074048,
    sha256: '7ec3d5cfd560c5eac34e6c377c0bbc2bda389b282dca2b28bc31e621d26929a7',
    priority: 25, minAvailableGiB: 8.5, everyday: true, brickBreaker: true, rawGame: true },
  { file: 'microsoft_Phi-4-mini-instruct-Q4_K_M.gguf', sizeBytes: 2491874688,
    sha256: '01999f17c39cc3074afae5e9c539bc82d45f2dd7faa3917c66cbef76fce8c0c2',
    priority: 20, minAvailableGiB: 6.5, everyday: false, brickBreaker: true, rawGame: false },
  { file: 'Qwen3.5-4B-Q4_K_M.gguf', sizeBytes: 2740937888,
    sha256: '00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4',
    priority: 30, minAvailableGiB: 5.5, everyday: true, brickBreaker: true, rawGame: true },
];

export function modelCapability(file: Pick<BundledModel, 'file' | 'sizeBytes' | 'sha256'>): ModelCapability | undefined {
  return MODEL_CAPABILITIES.find(e => e.sha256 === file.sha256 && e.file === file.file && e.sizeBytes === file.sizeBytes);
}

/** Managed downloads are verified by the native downloader. Imported files
 * must additionally present their matching computed SHA. Labels do not qualify.
 */
export function installedCapability(m: {path: string; sizeBytes: number | null; checked: boolean; appManaged: boolean; sha256?: string | null}): ModelCapability | undefined {
  if (!m.checked) return undefined;
  const file = m.path.split(/[\\/]/).pop();
  return MODEL_CAPABILITIES.find(e => e.file === file && e.sizeBytes === m.sizeBytes
    && (m.sha256 ? m.sha256 === e.sha256 : m.appManaged));
}

/** The legacy 0.6B weights can still answer an explicit, context-free chat. */
export function simpleChatOnly(model: { id?: string; programId?: string; name?: string; file?: string | null; sha256?: string | null }): boolean {
  if (model.sha256 === QWEN3_0_6B.sha256 || model.id === QWEN3_0_6B.id || model.programId === QWEN3_0_6B.id) return true;
  return [model.id, model.programId, model.name, model.file].some(value =>
    /(?:^|[^a-z0-9])qwen[ ._-]*3[ ._-]+0[ ._-]6b(?=$|[^a-z0-9])/i.test(value ?? ""));
}

export function localRequestNeedsLargerModel(
  model: { id?: string; programId?: string; name?: string; file?: string | null; sha256?: string | null },
  question: string,
  attachmentCount = 0,
): boolean {
  const small = simpleChatOnly(model) || model.id === QWEN3_1_7B.id || model.programId === QWEN3_1_7B.id
    || model.sha256 === QWEN3_1_7B.sha256 || [model.name, model.file].some(value =>
      /(?:^|[^a-z0-9])qwen[ ._-]*3[ ._·-]*1[._-]7b(?=$|[^a-z0-9])/i.test(value ?? ""));
  if (!small) return false;
  if (attachmentCount > 2 || question.trim().split(/\s+/).length > 400) return true;
  const length = /\b(\d{3,5})[- ]words?\b/i.exec(question);
  return (length !== null && Number(length[1]) >= 500)
    || /\b(?:comprehensive|in-depth|detailed)\b.{0,36}\b(?:analysis|report|proposal|review|research)\b/i.test(question);
}
