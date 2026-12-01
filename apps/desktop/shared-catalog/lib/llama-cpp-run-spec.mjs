// llama-cpp-run-spec.mjs — the single source of truth for the version-correct
// llama.cpp invocation the run-kit and executor emit for a hosted GGUF.
//
// WHY THIS EXISTS (runner-reconcile finding, 2026-09-22):
//   A live run proved the hosted `Qwen3-8B-Q4_K_M.gguf`
//   (sha256 120307ba…b449bd4) loads and answers coherently under BOTH ollama
//   0.17.7 AND llama.cpp build b10964. The earlier "ollama works / llama.cpp
//   fails" evidence was FALSE — it was flag drift: the old invocation used
//   `-no-cnv`, which current llama.cpp builds REJECT with
//   `error: invalid argument: -no-cnv`. The version-correct flag is `-st`
//   (`--single-turn`): it applies the model's embedded chat template, runs one
//   bounded turn, and exits — exactly what a copy-paste "get one answer" recipe
//   and the completion executor need. `-no-cnv` was a raw-completion opt-out on
//   OLD builds; on the pinned build it is gone.
//
//   So llama.cpp is a PROVEN runner. The bug was the run-kit emitting a stale
//   argument (an unpinned `-p …` completion that drops a chat-template model
//   into interactive mode, or the removed `-no-cnv`), not a load/inference
//   failure. Pinning the tested build here keeps the emitted command
//   reproducible and stops a silent break the next time a flag is renamed.
//
// Pure, dependency-free, deterministic. No I/O, no Date.now/Math.random.

// The llama.cpp build the runner-reconcile run actually exercised end-to-end
// (byte-verified file loaded on Metal, coherent answer, exit 0). Pin it so the
// emitted argv is reproducible and version-correct for a known binary.
export const LLAMA_CPP_TESTED_BUILD = "b10964";
export const LLAMA_CPP_TESTED_COMMIT = "b29c606e2";
export const LLAMA_CPP_TESTED_BUILD_LABEL = `${LLAMA_CPP_TESTED_BUILD}-${LLAMA_CPP_TESTED_COMMIT}`;
// The `llama-cli --version` self-report string observed for the tested build.
export const LLAMA_CPP_TESTED_VERSION = "0.4.1";
export const LLAMA_CPP_TESTED_AT = "2026-09-22";

// The single-turn flag: applies the embedded chat template, runs ONE turn, exits.
export const LLAMA_CPP_SINGLE_TURN_FLAG = "-st";
export const LLAMA_CPP_SINGLE_TURN_FLAG_LONG = "--single-turn";

// Flags removed / renamed on the pinned build. Emitting any of these produces
// `error: invalid argument` on build b10964+. We refuse to emit them.
export const LLAMA_CPP_REMOVED_FLAGS = Object.freeze(["-no-cnv", "--no-cnv"]);

function assertNoRemovedFlag(token) {
  if (LLAMA_CPP_REMOVED_FLAGS.includes(token)) {
    throw new Error(`llama-cpp-run-spec: removed flag ${token} is rejected by llama.cpp ${LLAMA_CPP_TESTED_BUILD}; use ${LLAMA_CPP_SINGLE_TURN_FLAG}`);
  }
}

/**
 * The version-correct llama-cli argv (executable EXCLUDED) for a single-turn
 * completion against a local GGUF on the pinned build. This is the vector the
 * executor spawns and the run-kit renders.
 *
 * @param {object} args
 * @param {string} args.modelPath      path/token for `-m`
 * @param {string} args.prompt         user prompt for `-p`
 * @param {number} [args.maxNewTokens] bounded generation budget for `-n`
 * @param {boolean} [args.noDisplayPrompt] add `--no-display-prompt` so stdout is
 *                                          only the answer bytes (matches the
 *                                          runner-reconcile run spec).
 * @returns {string[]} frozen argv without the leading `llama-cli`
 */
export function llamaCppCompletionArgv({ modelPath, prompt, maxNewTokens = null, noDisplayPrompt = false } = {}) {
  const model = String(modelPath ?? "").trim();
  if (!model) throw new Error("llama-cpp-run-spec: modelPath is required");
  if (typeof prompt !== "string" || prompt.length === 0) throw new Error("llama-cpp-run-spec: prompt is required");
  assertNoRemovedFlag(model);
  const argv = ["-m", model, LLAMA_CPP_SINGLE_TURN_FLAG, "-p", prompt];
  if (maxNewTokens != null) {
    if (!Number.isInteger(maxNewTokens) || maxNewTokens <= 0) throw new Error("llama-cpp-run-spec: maxNewTokens must be a positive integer");
    argv.push("-n", String(maxNewTokens));
  }
  if (noDisplayPrompt) argv.push("--no-display-prompt");
  return Object.freeze(argv);
}

function shellQuote(value) {
  return `'${String(value == null ? "" : value).replaceAll("'", "'\\''")}'`;
}

/**
 * Human display string for the single-turn llama-cli command. FOR HUMANS to
 * copy-paste; every argument is single-quoted so nothing interpolates.
 *
 * @param {object} args see llamaCppCompletionArgv, plus:
 * @param {boolean} [args.quote=true] single-quote the model path (a filename
 *                                    baked into a novice recipe wants quoting;
 *                                    a bare `m.gguf` guidance token may not).
 */
export function llamaCppCliCommand({ modelPath, prompt, maxNewTokens = null, noDisplayPrompt = false, quote = true } = {}) {
  const model = String(modelPath ?? "").trim();
  if (!model) throw new Error("llama-cpp-run-spec: modelPath is required");
  assertNoRemovedFlag(model);
  const parts = ["llama-cli", "-m", quote ? shellQuote(model) : model, LLAMA_CPP_SINGLE_TURN_FLAG];
  if (prompt != null) parts.push("-p", shellQuote(prompt));
  if (maxNewTokens != null) {
    if (!Number.isInteger(maxNewTokens) || maxNewTokens <= 0) throw new Error("llama-cpp-run-spec: maxNewTokens must be a positive integer");
    parts.push("-n", String(maxNewTokens));
  }
  if (noDisplayPrompt) parts.push("--no-display-prompt");
  return parts.join(" ");
}

// The llama.cpp-FAMILY single-turn emitters (llama-cli AND llamafile) all carry
// the pinned `-st`. Any executable token that matches this is a one-shot chat
// completion that MUST be single-turn; the validator and ship scanner share
// the family definitions in this module.
export const LLAMA_CPP_FAMILY_EXECUTABLES = Object.freeze(["llama-cli", "llamafile"]);
// Include named .llamafile executables and JSON/text quote boundaries. The
// boundary is zero-width so raw-text consumers get the command, not its quote.
// Quoted shell arguments stay with their invocation; operators end the match.
export const LLAMA_CPP_FAMILY_COMMAND_RE = /(?<![^\s"';&|])(?:[^\s"';&|]+\/)?(?:llama-cli|llamafile|[^\s"';&|/]+\.llamafile)(?=$|[\s"';&|])(?:[^\n"';&|]|(?<=\s)"(?:\\.|[^"\\\n])*"|(?<=\s)'[^'\n]*')*/g;

const FAMILY_EXECUTABLE_RE = /^(?:[^\s"';&|]+\/)?(?:llama-cli|llamafile|[^\s"';&|/]+\.llamafile)$/;
const SHELL_TOKEN_RE = /(?:[^\s"'\\]|\\[\s\S]|"(?:\\[\s\S]|[^"\\])*"|'[^']*')+/g;

// Preserve offsets for normalization, including the original separators and
// whitespace. This is a small lexer for run lines, not a full shell parser.
// Quotes opening a text/JSON field delimit a blob; quotes following shell
// words delimit arguments (so a quoted model path cannot hide a later -st).
function shellInvocationRanges(text) {
  const ranges = [];
  let start = 0;
  let textQuote = null;
  for (let i = 0; i < text.length; i += 1) {
    const char = text[i];
    if (char === "\\") { i += 1; continue; }
    if (char === textQuote) {
      ranges.push([start, i]);
      start = i + 1;
      textQuote = null;
    } else if (char === '"' || char === "'") {
      const prefix = text.slice(start, i).trim();
      if (!prefix || "{:,[]".includes(prefix.at(-1))) {
        ranges.push([start, i]);
        start = i + 1;
        textQuote = char;
      } else {
        // Skip a quoted shell argument, including escaped double quotes.
        for (i += 1; i < text.length && text[i] !== char; i += 1) {
          if (char === '"' && text[i] === "\\") i += 1;
        }
      }
    } else if (char === ";" || char === "|" || char === "\n" || (char === "&" && text[i + 1] === "&")) {
      ranges.push([start, i]);
      if ((char === "|" || char === "&") && text[i + 1] === char) i += 1;
      start = i + 1;
    }
  }
  ranges.push([start, text.length]);
  return ranges;
}

/** Split shell commands or quoted text/JSON fields into invocation segments. */
export function splitShellInvocations(command = "") {
  const text = String(command ?? "");
  return shellInvocationRanges(text).map(([start, end]) => text.slice(start, end).trim()).filter(Boolean);
}

function invocationTokens(invocation) {
  return [...invocation.matchAll(SHELL_TOKEN_RE)];
}

function isFamilyInvocation(tokens) {
  return FAMILY_EXECUTABLE_RE.test(tokens[0]?.[0] || "");
}

/** Return each family invocation whose own tokens lack the pinned -st flag. */
export function llamaFamilyInvocationsMissingSingleTurn(text = "") {
  return splitShellInvocations(text).filter((invocation) => {
    const tokens = invocationTokens(invocation);
    return isFamilyInvocation(tokens) && !tokens.some(([token]) => token === LLAMA_CPP_SINGLE_TURN_FLAG);
  });
}

/** Add -st to each bare family invocation, preserving all other command text. */
export function normalizeLlamaFamilySingleTurn(command = "") {
  let text = String(command ?? "");
  // Work backwards so insertions do not change the remaining source offsets.
  for (const [start, end] of shellInvocationRanges(text).reverse()) {
    const invocation = text.slice(start, end);
    const tokens = invocationTokens(invocation);
    if (!isFamilyInvocation(tokens) || tokens.some(([token]) => token === LLAMA_CPP_SINGLE_TURN_FLAG)) continue;
    const prompt = tokens.find(([token]) => token === "-p");
    const offset = start + (prompt ? prompt.index : invocation.trimEnd().length);
    const flag = prompt ? `${LLAMA_CPP_SINGLE_TURN_FLAG} ` : ` ${LLAMA_CPP_SINGLE_TURN_FLAG}`;
    text = text.slice(0, offset) + flag + text.slice(offset);
  }
  return text;
}

/**
 * True when a shell command string invokes a llama.cpp-family one-shot binary
 * (llama-cli / llamafile) — i.e. it MUST carry the single-turn flag.
 */
export function isLlamaCppFamilyCommand(command = "") {
  const re = new RegExp(LLAMA_CPP_FAMILY_COMMAND_RE.source);
  return re.test(String(command || ""));
}

/** A short, honest note explaining the flag + the pinned build. */
export function llamaCppPinNote() {
  return `${LLAMA_CPP_SINGLE_TURN_FLAG} (${LLAMA_CPP_SINGLE_TURN_FLAG_LONG}) runs one turn with the model's embedded chat template and exits — tested on llama.cpp ${LLAMA_CPP_TESTED_BUILD_LABEL}. The old ${LLAMA_CPP_REMOVED_FLAGS[0]} flag was removed and is rejected by current builds.`;
}

export const LLAMA_CPP_RUN_SPEC = Object.freeze({
  testedBuild: LLAMA_CPP_TESTED_BUILD,
  testedCommit: LLAMA_CPP_TESTED_COMMIT,
  testedBuildLabel: LLAMA_CPP_TESTED_BUILD_LABEL,
  testedVersion: LLAMA_CPP_TESTED_VERSION,
  testedAt: LLAMA_CPP_TESTED_AT,
  singleTurnFlag: LLAMA_CPP_SINGLE_TURN_FLAG,
  singleTurnFlagLong: LLAMA_CPP_SINGLE_TURN_FLAG_LONG,
  removedFlags: LLAMA_CPP_REMOVED_FLAGS,
});
