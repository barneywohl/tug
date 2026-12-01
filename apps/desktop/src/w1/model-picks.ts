import { STARTER } from './starter-model';

/** Navigation suggestions from the site's curated shelf, not cached download
 * permissions. Every selection opens the existing fresh file/fit checks. */
export type ModelPick = { id: string; repo: string; label: string; note: string; size: string; minMemoryGb: number };
const LEGACY_SETUP_PICK: ModelPick = { ...STARTER, label: 'Qwen 3 · 0.6B', note: 'A small first download for everyday questions.', size: 'About 484 MB', minMemoryGb: 8 };
const SMALL: ModelPick[] = [
  { id: 'hf-model-qwen-qwen2-5-1-5b-instruct-gguf', repo: 'Qwen/Qwen2.5-1.5B-Instruct-GGUF', label: 'Qwen 2.5 · 1.5B', note: 'Another compact choice for writing and chat.', size: 'About 1.1 GB', minMemoryGb: 8 },
  { id: 'hf-model-thebloke-tinyllama-1-1b-chat-v1-0-gguf', repo: 'TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF', label: 'TinyLlama · 1.1B', note: 'A lightweight alternative for simple conversations.', size: 'About 669 MB', minMemoryGb: 8 },
];
const LARGER: ModelPick = { id: 'hf-model-bartowski-mistral-7b-instruct-v0-3-gguf', repo: 'bartowski/Mistral-7B-Instruct-v0.3-GGUF', label: 'Mistral · 7B', note: 'A larger chat option when you have more memory.', size: 'About 4.4 GB', minMemoryGb: 16 };
export function machinePicks(memoryBytes: number, starter = LEGACY_SETUP_PICK): ModelPick[] {
  const gb = memoryBytes / 1024 ** 3;
  const candidates = gb >= 16 ? [starter, SMALL[0], LARGER] : [starter, ...SMALL];
  // Unknown memory never becomes an assertion that a model fits.
  return gb > 0 ? candidates.filter(p => Math.round(gb) >= p.minMemoryGb) : candidates;
}
