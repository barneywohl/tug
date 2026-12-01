/** A failed prompt stays in this app while the user gets a different model. */
import { QWEN3_1_7B } from '../home/bundled-models';
export const RECOMMENDED_CHAT_REPO = QWEN3_1_7B.repo;
let requested = false;
let prompt: string | null = null;

export function preserveRecoveryPrompt(text: string) {
  prompt = text.trim() || null;
}
export function requestRecommendedChat(text: string) {
  preserveRecoveryPrompt(text);
  requested = true;
}
export function takeRecommendedChatRequest(): boolean {
  const value = requested;
  requested = false;
  return value;
}
export function takeRecoveredPrompt(): string | null {
  const value = prompt;
  prompt = null;
  return value;
}
