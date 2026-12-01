export const LLAMA_CPP_TESTED_BUILD: string;
export const LLAMA_CPP_TESTED_COMMIT: string;
export const LLAMA_CPP_TESTED_BUILD_LABEL: string;
export const LLAMA_CPP_TESTED_VERSION: string;
export const LLAMA_CPP_TESTED_AT: string;
export const LLAMA_CPP_SINGLE_TURN_FLAG: string;
export const LLAMA_CPP_SINGLE_TURN_FLAG_LONG: string;
export const LLAMA_CPP_REMOVED_FLAGS: readonly string[];
export function llamaCppCompletionArgv(args?: {
  modelPath: string;
  prompt: string;
  maxNewTokens?: number | null;
  noDisplayPrompt?: boolean;
}): readonly string[];
export function llamaCppCliCommand(args?: {
  modelPath: string;
  prompt?: string | null;
  maxNewTokens?: number | null;
  noDisplayPrompt?: boolean;
  quote?: boolean;
}): string;
export const LLAMA_CPP_FAMILY_EXECUTABLES: readonly string[];
export const LLAMA_CPP_FAMILY_COMMAND_RE: RegExp;
export function splitShellInvocations(command?: string): string[];
export function llamaFamilyInvocationsMissingSingleTurn(text?: string): string[];
export function normalizeLlamaFamilySingleTurn(command?: string): string;
export function isLlamaCppFamilyCommand(command?: string): boolean;
export function llamaCppPinNote(): string;
export const LLAMA_CPP_RUN_SPEC: {
  readonly testedBuild: string;
  readonly testedCommit: string;
  readonly testedBuildLabel: string;
  readonly testedVersion: string;
  readonly testedAt: string;
  readonly singleTurnFlag: string;
  readonly singleTurnFlagLong: string;
  readonly removedFlags: readonly string[];
};
