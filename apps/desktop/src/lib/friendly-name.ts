/**
 * Plain model names for people, not file names: "Qwen3-8B-GGUF",
 * "Qwen3-8B-Q4_K_M.gguf" and "Qwen 3 · 8B" all read "Qwen 3". Size words
 * replace parameter counts where a size matters. Download sizes and time
 * estimates come from the real file size, never from the name.
 */
import { fmtGb } from "./format";
import { uxPolishOn } from "../ux-polish/flag";

const GB = 1e9;

/**
 * tug-ux-polish-op12: with VITE_HB_TUG_UX_POLISH_1118 every surface names a model the same way, size included
 * ("LFM 2.5 1.2B", "Qwen 3 0.6B", "Gemma 4 E4B"). Testers saw "LFM 2.5" in one place and "230M" in another.
 */
export function friendlyModelName(raw: string | null | undefined): string {
  return uxPolishOn() ? polishedName(raw) : familyName(raw);
}

/** Repository identifiers carry an owner prefix that is separate from the model name. */
export function friendlyRepoName(repo: string): string {
  return uxPolishOn() ? polishedName(repo.trim()) : familyName(repo);
}

/** The one display name: family plus the parameter count that tells related files apart. */
export function modelDisplayName(raw: string | null | undefined): string {
  if (!raw) return "";
  if (raw.includes("/")) return raw.trim();
  // A name the person typed (Library Rename) is theirs: only file-like names are reformatted.
  if (!fileLike(raw)) return String(raw).trim();
  const effective = String(raw).match(/(?:^|[^a-z0-9])(E\d+B)(?=$|[^a-z0-9])/i);
  if (effective) return `${familyName(String(raw).replace(effective[1], " "))} ${effective[1].toUpperCase()}`.trim();
  return baseDistinctName(raw);
}

const fileLike = (raw: string): boolean => /\d(?:\.\d+)?[bm](?![a-z])|\.gguf$|[-_.]i?q\d|·|^[^\s]+[-_][^\s]+$/i.test(String(raw));

/** Short all-lowercase family names that are acronyms ("glm-4-9b" reads "GLM 4 9B"). */
const ACRONYMS = new Set(["glm", "lfm", "gpt", "mpt", "rwkv", "olmo", "bge", "e5", "smol"]);

const SIZE = /^\d+(?:\.\d+)?[bm]$/i; // main parameter count: 8B, 0.6B, 230M
const ACTIVE = /^[ae]\d+(?:\.\d+)?b$/i; // MoE active (A3B) or effective (E4B) size
const NOISE = /^(?:gguf|mlx|awq|gptq|exl2|imat|i1|ud|instruct|chat|it|v\d+(?:\.\d+)*)$/i;

/**
 * True only for values that look like a model file or repository id. A name the person typed ("glm-notes",
 * "Work-Model", "my 7b thing") is never rewritten (tug-windows-ux-r2 review F1).
 */
function looksLikeModelId(text: string, isRepo: boolean): boolean {
  if (/·/.test(text)) return true; // our own "Qwen 3 · 8B" label
  if (/\s/.test(text)) return /^[a-z][a-z-]*\d+(?:\.\d+)?(?:\s+(?:\d+(?:\.\d+)?[bm]|[ae]\d+(?:\.\d+)?b))+$/i.test(text); // "Qwen3 0.6B"
  if (isRepo || /\.gguf$/i.test(text)) return true;
  return text.split(/[-_]+/).some((t) => SIZE.test(t) || ACTIVE.test(t));
}

/**
 * tug-windows-ux-polish (19 Nov): Discover read "gemma 4 E" and "glm 4 IMat 9B" on Windows. With the polish flag every
 * surface uses this one name: owner prefix dropped, file and quantisation tags removed, every size kept in id order
 * ("Qwen 3 30B A3B"), a lowercase family capitalised. A name the person typed is left alone.
 */
function polishedName(raw: string | null | undefined): string {
  if (!raw) return "";
  const text = String(raw).trim();
  const isRepo = /^[^\s/]+\/[^\s/]+$/.test(text);
  // Any other name with a slash is the person's own and stays as typed.
  if (text.includes("/") && !isRepo) return text;
  const bare = isRepo ? text.split("/").pop() || text : text;
  if (!looksLikeModelId(bare, isRepo)) return bare;
  let s = bare.replace(/\.gguf$/i, "").replace(/[-_. ]?(?:gguf|mlx|awq|gptq|exl2)$/i, "");
  s = s.replace(/[-_. ](?:i?q\d(?:_[a-z0-9]+)*|f16|bf16|fp16|f32)$/i, "").replace(/·/g, " ");
  const words: string[] = [];
  for (const t of s.split(/[-_\s]+/).filter(Boolean)) {
    if (NOISE.test(t)) continue;
    if (SIZE.test(t) || ACTIVE.test(t)) { words.push(t.toUpperCase()); continue; }
    // "Qwen3" reads "Qwen 3", "LFM2.5" reads "LFM 2.5"; a one-letter tag such as "R1" stays whole.
    const m = t.match(/^([a-z]{2,})(\d+(?:\.\d+)?)$/i);
    if (m) words.push(m[1], m[2]); else words.push(t);
  }
  if (!words.length) return bare;
  if (/^[a-z0-9]+$/.test(words[0])) words[0] = ACRONYMS.has(words[0]) ? words[0].toUpperCase() : words[0][0].toUpperCase() + words[0].slice(1);
  return words.join(" ");
}

/** The family alone, without size: "Qwen3-8B-Q4_K_M.gguf" reads "Qwen 3". */
export function familyName(raw: string | null | undefined): string {
  if (!raw) return "";
  let s = String(raw).split("/").pop() ?? "";
  s = s.replace(/\.gguf$/i, "").replace(/[-_. ]?(gguf|mlx|awq|gptq|exl2)$/i, "");
  s = s.replace(/[-_. ]?(i?q\d(_[a-z0-9]+)*|f16|bf16|fp16|f32)$/i, "");
  s = s.split("·")[0];
  s = s.replace(/[-_ ]?(instruct|chat|it)$/i, "");
  // Drop parameter counts ("8B", "0.6B", "A3B", "MoE-30B-A3B").
  s = s.replace(/[-_ ]?\d+(\.\d+)?[bm](?![a-z])/gi, "").replace(/[-_ ]?a\d+(\.\d+)?b\b/gi, "");
  s = s.replace(/[-_]+/g, " ").replace(/\b(instruct|chat|it|v\d+(\.\d+)*)\b/gi, " ");
  s = s.replace(/([a-z])(\d)/gi, "$1 $2").replace(/\s+/g, " ").trim();
  return s || String(raw);
}

/** "Small", "Medium size", … from the download size of the exact file. */
export function sizeWord(bytes: number): string {
  if (!(bytes > 0)) return "";
  if (bytes < 1 * GB) return "Extra small";
  if (bytes < 2 * GB) return "Small";
  if (bytes < 4 * GB) return "Medium size";
  if (bytes < 7 * GB) return "Large";
  return "Extra large";
}

/** "Fast Wi-Fi" for the estimate: 200 Mbit/s. Only ever shown as "about". */
export const FAST_WIFI_BYTES_PER_SEC = 25e6;

/** "about 3 min" from a size and a speed (measured, or the fast Wi-Fi assumption). Never a promise. */
export function aboutMinutes(bytes: number, bytesPerSec = FAST_WIFI_BYTES_PER_SEC): string {
  if (!(bytes > 0) || !(bytesPerSec > 0)) return "";
  const s = bytes / bytesPerSec;
  if (s < 60) return "under a minute";
  const m = Math.round(s / 60);
  if (m < 60) return `about ${m} min`;
  const h = Math.floor(m / 60), r = m % 60;
  return `about ${h} h${r ? ` ${r} min` : ""}`;
}

/** "About 5 GB", "About 2.5 GB" — one decimal under 10 GB (dropped when .0), MB under 1 GB. */
export function aboutSize(bytes: number): string {
  return bytes > 0 ? `About ${fmtGb(bytes)}` : "";
}


/** Keep the parameter count visible when distinguishing related model variants. */
export function distinctModelName(raw: string | null | undefined): string {
  return uxPolishOn() ? polishedName(raw) : baseDistinctName(raw);
}

function baseDistinctName(raw: string | null | undefined): string {
  const name = familyName(raw);
  const match = raw?.match(/(?:^|[^a-z0-9])(\d+(?:\.\d+)?[bBmM])(?=$|[^a-z0-9])/i);
  return match ? `${name} ${match[1].toUpperCase()}` : name;
}
