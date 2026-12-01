// Browser-safe P0 selection core. This does not fetch, authorize bytes, start an
// engine, or certify a run. Native callers supply their installed runtime's
// capabilities and fit.rs answers bound to the same file and context.
import { isShardedWeightPath, isSideFile, selectDefaultDownload } from './default-download.mjs';

export const DESKTOP_RUN_PLAN_SCHEMA = 'hugging-bay.desktop-run-plan.v1';
const digest = value => typeof value === 'string' && /^[a-f0-9]{64}$/i.test(value) ? value.toLowerCase() : null;
const identifier = value => typeof value === 'string' && /^[a-z0-9][a-z0-9._-]{0,199}$/i.test(value);
const repoName = value => typeof value === 'string' && /^[a-z0-9][a-z0-9._-]{0,95}\/[a-z0-9][a-z0-9._-]{0,199}$/i.test(value);
const relativePath = value => typeof value === 'string' && value.length <= 512
  && /^[a-z0-9_./ -]+\.gguf$/i.test(value)
  && value.split('/').every(part => part && part !== '.' && part !== '..');
const uncertain = value => [value?.stale, value?.degraded, value?.partial, value?.unconfirmed].includes(true);
const executionBlocked = value => value?.executionPolicy === 'blocked' || value?.authorityMode === 'private-download-only';

/** Existing in-app catalog API, including full rows and bounded paging. */
export function desktopCatalogPath({ query = '', cursor = 0, limit = 48 } = {}) {
  if (typeof query !== 'string' || query.length > 512 || /[\x00-\x1f\x7f]/.test(query)
    || !Number.isSafeInteger(cursor) || cursor < 0
    || !Number.isSafeInteger(limit) || limit < 1 || limit > 60) return null;
  const params = new URLSearchParams({ format: 'gguf', sort: 'ready', limit: String(limit), summary: '0' });
  if (query.trim()) params.set('q', query.trim());
  if (cursor) params.set('cursor', String(cursor));
  return `/api/v1/search?${params}`;
}

function downloadUrlFor(file, artifactId) {
  try {
    const url = new URL(file.downloadUrl);
    const prefix = `/api/downloads/${encodeURIComponent(artifactId)}/`;
    // Review builds may replay a saved catalog plan against an isolated loopback origin.
    const reviewLoopback = typeof __HB_REVIEW_HOOKS__ !== 'undefined' && __HB_REVIEW_HOOKS__ === true
      && url.protocol === 'http:' && url.hostname === '127.0.0.1';
    if ((url.origin !== 'https://huggingbay.xyz' && !reviewLoopback) || url.username || url.password || url.search || url.hash
      || !url.pathname.startsWith(prefix) || decodeURIComponent(url.pathname.slice(prefix.length)) !== file.path) return null;
    return url.href;
  } catch { return null; }
}

function evaluateFile(file, artifactId, runtime, fits, contextTokens, clusterBudgetBytes) {
  if (!relativePath(file?.path) || String(file.format).toLowerCase() !== 'gguf'
    || isSideFile(file.path) || file.role === 'support' || file.role === 'adapter'
    || isShardedWeightPath(file.path) || file.run?.sharded === true) return { status: 'unsupported', reason: 'single-gguf-weight-required' };
  if (executionBlocked(file) || executionBlocked(file.run)) return { status: 'unsupported', reason: 'execution-blocked' };
  if (uncertain(file) || file.readiness === 'unknown') return { status: 'unknown', reason: 'file-readiness-unknown' };
  if (file.downloadReady !== true || (file.readiness != null && file.readiness !== 'ready')) return { status: 'unavailable', reason: 'file-not-downloadable' };
  const sha256 = digest(file.sha256);
  const url = downloadUrlFor(file, artifactId);
  if (!sha256 || !Number.isSafeInteger(file.sizeBytes) || file.sizeBytes <= 0 || !url) return { status: 'unknown', reason: 'file-identity-incomplete' };
  const contract = file.run?.chatContract;
  if (contract?.available !== true || digest(contract.sourceFileSha256) !== sha256
    || !digest(contract.templateSha256) || !contract.architecture) return { status: 'unknown', reason: 'chat-template-unproven' };
  if (runtime?.available !== true || runtime.id !== 'llama.cpp' || typeof runtime.version !== 'string' || !runtime.version.trim()
    || !Array.isArray(runtime.chatArchitectures)) return { status: 'unknown', reason: 'runtime-capabilities-unknown' };
  if (!runtime.chatArchitectures.includes(contract.architecture)) return { status: 'unsupported', reason: 'architecture-unsupported' };
  if (Number.isInteger(contract.contextLength) && contract.contextLength > 0 && contextTokens > contract.contextLength) return { status: 'unsupported', reason: 'context-unsupported' };
  // fits come from the native fit rule. File, SHA, size and context must still
  // match: a cached answer for an earlier quant or context is not evidence.
  const matching = fits.filter(row => row?.path === file.path && digest(row.sha256) === sha256
    && row.sizeBytes === file.sizeBytes && row.contextTokens === contextTokens);
  const fit = matching.length === 1 ? matching[0].fit : null;
  if (!fit || !Number.isSafeInteger(fit.machineBytes) || fit.machineBytes <= 0
    || !Number.isSafeInteger(fit.needsBytes) || fit.needsBytes <= 0
    || !['fits', 'tight', 'tooBig'].includes(fit.class)) return { status: 'unknown', reason: 'fit-unknown' };
  const across = fit.class === 'tooBig' && Number.isSafeInteger(clusterBudgetBytes)
    && clusterBudgetBytes > 0 && fit.needsBytes <= clusterBudgetBytes;
  if (fit.class === 'tooBig' && !across) return { status: 'too_big', reason: 'does-not-fit' };
  return { status: across ? 'ready_across_computers' : 'ready_to_download',
    reason: across ? 'fits-across-paired-computers' : 'compatible-estimate', file: {
    path: file.path, sha256, sizeBytes: file.sizeBytes, downloadUrl: url,
    architecture: contract.architecture, templateSha256: digest(contract.templateSha256),
    contextTokens, fit: { class: fit.class, needsBytes: fit.needsBytes, machineBytes: fit.machineBytes },
  } };
}

/**
 * Project a fresh download-plan into a local GGUF chat choice. target is the
 * sibling lane's {model, repo, file} hbay://chat identity, never a remote URL.
 * Missing evidence abstains. An explicit target never falls back to a sibling.
 * The returned URL still needs the native downloader's fresh serve check.
 */
export function planDesktopChatRun({ downloadPlan, runtime, fits = [], target = null, contextTokens = 4096, clusterBudgetBytes = null } = {}) {
  const result = (status, reason, extra = {}) => ({ schemaVersion: DESKTOP_RUN_PLAN_SCHEMA, status, reason, selection: null, ...extra });
  const plan = downloadPlan;
  const id = plan?.artifactId;
  const repo = plan?.artifact?.repo;
  if (!identifier(id) || !repoName(repo) || (plan.artifact.id != null && plan.artifact.id !== id)
    || !Array.isArray(plan.files) || !Array.isArray(fits)
    || !Number.isSafeInteger(contextTokens) || contextTokens < 1) return result('unknown', 'plan-invalid');
  if (target && (target.model !== id || target.repo !== repo || !relativePath(target.file))) return result('conflict', 'target-identity-changed');
  if (executionBlocked(plan) || executionBlocked(plan.artifact) || executionBlocked(plan.serve)) return result('unsupported', 'execution-blocked');
  if (uncertain(plan) || uncertain(plan.serve) || plan.serve?.readiness === 'unknown') return result('unknown', 'plan-readiness-unknown');
  if (plan.serve?.downloadReady !== true || (plan.serve.readiness != null && plan.serve.readiness !== 'ready')) return result('unavailable', 'plan-not-downloadable');
  const task = plan.artifact.task;
  if (task && !['text-generation', 'conversational', 'text2text-generation', 'general'].includes(task)) return result('unsupported', 'task-not-chat');
  const paths = new Set();
  for (const file of plan.files) {
    if (!file || typeof file.path !== 'string' || paths.has(file.path)) return result('unknown', 'file-inventory-ambiguous');
    paths.add(file.path);
  }
  const candidates = target ? plan.files.filter(file => file.path === target.file) : plan.files;
  if (!candidates.length) return result(target ? 'conflict' : 'unavailable', target ? 'target-file-missing' : 'no-files');
  const evaluated = candidates.map(file => ({ file, answer: evaluateFile(file, id, runtime, fits, contextTokens, clusterBudgetBytes) }));
  const local = evaluated.filter(row => row.answer.status === 'ready_to_download');
  const ready = local.length ? local : evaluated.filter(row => row.answer.status === 'ready_across_computers');
  const group = selectDefaultDownload(ready.map(row => row.file), { selectedPath: target?.file || '', inventory: plan.files });
  const selected = group && ready.find(row => row.file.path === group.primary.path);
  if (selected) return result(selected.answer.status, selected.answer.reason, {
    selection: { artifactId: id, repo, runtime: { id: runtime.id, version: runtime.version }, ...selected.answer.file },
  });
  if (ready.length) return result('unknown', 'weight-selection-ambiguous');
  // An uncertainty may hide a usable quant. Never call the entire model too big
  // merely because one known quant is too big while another is unresolved.
  const priority = ['unknown', 'too_big', 'unavailable', 'unsupported'];
  const answer = priority.map(status => evaluated.find(row => row.answer.status === status)?.answer).find(Boolean);
  return result(answer.status, answer.reason);
}
