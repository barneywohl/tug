import { api } from "../lib/bridge";
import { catalogStore } from "../lib/catalog-store";
const REPO = /^[A-Za-z0-9][A-Za-z0-9._-]{0,95}\/[A-Za-z0-9][A-Za-z0-9._-]{0,199}$/;
/** Pure navigation only. No fetch to a pasted host and no inferred download URL. */
export function hfRepo(input: string): string | null {
  const text = input.trim();
  if (REPO.test(text)) return text;
  const normalized = /^(?:huggingface\.co|hf\.co)\//i.test(text) ? `https://${text}` : text;
  let url: URL;
  try { url = new URL(normalized); } catch { return null; }
  if (url.protocol !== "https:" || !["huggingface.co", "www.huggingface.co", "hf.co"].includes(url.hostname)
    || url.username || url.password || url.port || /%2f|%5c|\\|\/\.\.?\//i.test(text)) return null;
  const parts = url.pathname.split("/").filter(Boolean);
  if (["datasets", "spaces", "organizations", "collections", "models"].includes(parts[0])) return null;
  const repo = parts.slice(0, 2).join("/");
  return parts.length >= 2 && REPO.test(repo) ? repo : null;
}
export function looksLikeLink(input: string): boolean { return /:\/\/|^(?:www\.)?(?:huggingface\.co|hf\.co)\//i.test(input.trim()); }
export async function verifiedRepoTarget(repo: string): Promise<string> {
  const id = await api.resolveRepo(repo);
  const check = await api.serveCheck(id, () => {});
  if (check.artifactId !== id || check.program?.repo.toLowerCase() !== repo.toLowerCase()) throw new Error("The catalog returned a different model. Try again.");
  if (!check.downloadReady || !check.files.some(f => f.downloadUrl && /^[a-f0-9]{64}$/i.test(f.sha256 ?? ""))) {
    throw new Error(`No verified download files are available for ${repo} yet. Try another model.`);
  }
  catalogStore.rememberProgram(check.program);
  catalogStore.applyPlan(id, check);
  return id;
}
