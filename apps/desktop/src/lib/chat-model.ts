import type { Program } from './bridge';
import { qualifiedTextChatModel } from './qualified-text-chat';

export function modelFilePresent(model: { sizeBytes?: number | null }): boolean {
  return model.sizeBytes === undefined || (model.sizeBytes !== null && model.sizeBytes > 0);
}

/** Older caches may omit native evidence; a lone safetensors file is not a runtime. */
export function isLibraryChatCandidate(model: { path: string; name?: string; chatCandidate?: boolean; sizeBytes?: number | null }): boolean {
  return modelFilePresent(model) && !nonChatModel({ task: '', ...model }) && (model.chatCandidate ?? /\.gguf$/i.test(model.path));
}

export type NonChatModel = { kind: 'embedding' | 'vision' | 'other'; title: string; purpose: string; limitation: string };

/** Declared tasks describe purpose, never permission to download or run bytes. */
export function nonChatModel(program: Pick<Program, 'task'> & Partial<Pick<Program, 'repo' | 'name' | 'fileName'>> & { path?: string }): NonChatModel | null {
  // A chat-like repository name and small download do not establish runtime
  // support. These encoder/decoder families cannot use this app's chat path.
  const names = [program.repo, program.name, program.fileName, program.path].filter(Boolean).join(' ');
  if (/(?:^|[\s/_.-])(?:m?t5|umt5|byt5|t5encoder)(?:$|[\s/_.-])/i.test(names)) return {
    kind: 'other', title: 'Unavailable for chat',
    purpose: 'This is a text-to-text model.',
    limitation: 'This model uses an architecture that this app cannot use for chat. Choose the recommended Qwen chat model instead.',
  };
  const task = program.task.toLowerCase();
  if (['vision', 'image-text-to-text'].includes(task) && qualifiedTextChatModel(program.repo, program.fileName)) return null;
  if (!task || ['text-generation', 'conversational', 'text2text-generation', 'general'].includes(task)) return null;
  if (['embedding', 'feature-extraction', 'sentence-similarity', 'text-embedding'].includes(task)) return {
    kind: 'embedding', title: 'Embedding model',
    purpose: 'Creates numerical representations of text for semantic search and similarity.',
    limitation: 'Embedding tools are not available in this app yet. This model cannot generate chat replies.',
  };
  if (['vision', 'image-text-to-text', 'visual-question-answering', 'image-to-text', 'image-classification', 'object-detection', 'image-segmentation', 'video-text-to-text'].includes(task)) return {
    kind: 'vision', title: 'Vision model', purpose: 'Designed to work with images.',
    limitation: 'Image input is not available in this app yet, so this model cannot be used for chat here.',
  };
  return {
    kind: 'other', title: 'Model for another task', purpose: `Task: ${program.task}.`,
    limitation: 'This model’s task is not supported in the app yet.',
  };
}

// A generation task alone also describes base models. First chat needs both.
export function isStarterChat(program: Program): boolean {
  const name = (program.repo || program.name).split('/').pop() || '';
  const qualified = qualifiedTextChatModel(program.repo, program.fileName);
  return !nonChatModel(program) && (qualified || ['text-generation', 'conversational', 'text2text-generation'].includes(program.task.toLowerCase()))
    && !/(?:^|[-_.])(?:base|embedding|embed|reranker)(?:$|[-_.])/i.test(name)
    && (!!qualified || /(?:instruct|chat|(?:^|[-_.])it(?:$|[-_.])|^Qwen3-[\d.]+B(?:-GGUF)?$)/i.test(name))
    && /\.gguf$/i.test(program.fileName || '');
}

/** The chat history list shows when the Labs preference is on, or as soon as there is
 * more than one conversation to go back to (earlier chats must stay reachable). */
export function showChatHistory(prefOn: boolean, chatCount: number): boolean {
  return prefOn || chatCount > 1;
}
