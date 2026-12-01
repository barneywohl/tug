import { GEMMA4_E4B, QWEN35_4B, QWEN35_9B } from '../home/bundled-models';

// These exact GGUF weights have text-generation receipts in model-capability.ts.
// A multimodal catalog label does not make their text decoder vision-only.
const TEXT_CHAT_MODELS = [QWEN35_4B, QWEN35_9B, GEMMA4_E4B];

/** Classification only. Fresh download, execution, runtime and fit gates still apply. */
export function qualifiedTextChatModel(repo?: string, file?: string | null) {
  return TEXT_CHAT_MODELS.find(model => model.repo === repo && (!file || model.file === file));
}

/** Never extend a receipt to another repo, quant, hash, size or duplicate path. */
export function qualifiedTextChatProof(plan: Record<string, any>) {
  const model = qualifiedTextChatModel(plan.artifact?.repo);
  if (!model || !Array.isArray(plan.files)) return null;
  const files = plan.files.filter((file: any) => file?.path === model.file);
  if (files.length !== 1 || typeof files[0].sha256 !== 'string'
    || files[0].sha256.toLowerCase() !== model.sha256 || files[0].sizeBytes !== model.sizeBytes) return null;
  return { repo: model.repo, file: model.file, sha256: model.sha256, sizeBytes: model.sizeBytes };
}
