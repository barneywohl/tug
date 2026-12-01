// Normalize typed catalog search and pasted Hugging Face repo URLs for /api/v1/search and /api/v1/resolve.
const REPO = /^[a-z0-9][a-z0-9._-]{0,95}\/[a-z0-9][a-z0-9._-]{0,199}$/i;

function safeDecode(value = "") {
  try {
    return decodeURIComponent(String(value || ""));
  } catch {
    return String(value || "");
  }
}

function setRepo(result, owner, name) {
  const o = safeDecode(owner).trim();
  const n = safeDecode(name).trim().replace(/\.git$/i, "");
  result.owner = o;
  result.name = n;
  result.repo = REPO.test(`${o}/${n}`) ? `${o}/${n}` : "";
  result.kind = result.repo ? "repo" : "text";
  result.supported = Boolean(result.repo);
}

/** @returns {{ raw: string, kind: 'empty'|'text'|'repo'|'url', repo: string, owner: string, name: string, searchQuery: string, supported: boolean }} */
export function normalizeCatalogSearchInput(input = "") {
  const raw = String(input || "").trim();
  const result = {
    raw,
    kind: raw ? "text" : "empty",
    repo: "",
    owner: "",
    name: "",
    searchQuery: raw,
    supported: Boolean(raw),
  };
  if (!raw) {
    result.supported = false;
    return result;
  }
  if (REPO.test(raw)) {
    result.kind = "repo";
    const [owner, name] = raw.split("/");
    setRepo(result, owner, name);
    result.searchQuery = result.repo;
    return result;
  }
  try {
    const urlInput = /^(?:www\.)?(?:huggingface\.co|hf\.co)\//i.test(raw) ? `https://${raw}` : raw;
    const parsed = new URL(urlInput);
    const host = parsed.hostname.toLowerCase().replace(/^www\./, "");
    if (!["https:", "http:"].includes(parsed.protocol) || parsed.username || parsed.password || parsed.port
      || (host !== "huggingface.co" && host !== "hf.co")) return result;
    let segments = parsed.pathname.split("/").filter(Boolean);
    if (segments.length === 1 && safeDecode(segments[0]).includes("/")) {
      segments = safeDecode(segments[0]).split("/").filter(Boolean);
    }
    result.kind = "url";
    const first = segments[0] || "";
    if (first === "datasets" || first === "spaces") return result;
    const base = first === "models" ? 1 : 0;
    setRepo(result, segments[base], segments[base + 1]);
    result.searchQuery = result.repo || raw;
    return result;
  } catch {
    return result;
  }
}

export function resolveRepoSearchUrl(repo) {
  if (!REPO.test(repo)) return null;
  return `/api/v1/resolve?repo=${encodeURIComponent(repo)}`;
}

export function artifactDownloadPlanUrl(artifactId) {
  if (typeof artifactId !== "string" || !artifactId.trim()) return null;
  return `/api/v1/artifacts/${encodeURIComponent(artifactId.trim())}/download-plan`;
}
