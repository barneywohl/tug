import { isTauri } from './tauri';

export type ModelLinkFile = { path: string; sha256?: string; sizeBytes?: number };

export type ModelLink = {
  autoStart?: boolean;
  model: string;
  repo: string;
  file: string;
  sha256?: string;
  sizeBytes?: number;
  variant?: string;
  runtime?: 'gguf' | 'mlx';
  files?: ModelLinkFile[];
};

const PENDING_LINK = 'hb.pendingModelLink.v2';
const MAX_MODEL_BYTES = 2 ** 40; // Same ceiling as native download::MAX_DOWNLOAD_BYTES.
const digest = (value: unknown) => typeof value === 'string' && /^[a-f0-9]{64}$/i.test(value) ? value.toLowerCase() : null;
const identifier = (value: string, max: number) => value.length > 0 && value.length <= max && /^[a-z0-9][a-z0-9._-]*$/i.test(value);
const pathOk = (file: string) => file.length <= 512 && /^[a-z0-9_./ -]+$/i.test(file)
  && file.split('/').every(part => part && part !== '.' && part !== '..');
const pathAllowed = (file: string, runtime?: string) => {
  if (!pathOk(file) || file.includes('://')) return false;
  const lower = file.toLowerCase();
  const gguf = lower.endsWith('.gguf');
  const mlx = ['.npz', '.safetensors', '.json', '.model', '.txt', '.spm'].some(ext => lower.endsWith(ext));
  if (runtime === 'gguf') return gguf;
  if (runtime === 'mlx') return gguf || mlx;
  return gguf;
};

function parseStoredLink(value: unknown): ModelLink | null {
  if (!value || typeof value !== 'object') return null;
  const row = value as Record<string, unknown>;
  const model = typeof row.model === 'string' ? row.model : '';
  const repo = typeof row.repo === 'string' ? row.repo : '';
  const file = typeof row.file === 'string' ? row.file : '';
  if (row.runtime != null && row.runtime !== 'gguf' && row.runtime !== 'mlx') return null;
  if (row.variant != null && (typeof row.variant !== 'string' || !identifier(row.variant, 96))) return null;
  if (row.sizeBytes != null && (!Number.isSafeInteger(row.sizeBytes) || Number(row.sizeBytes) <= 0 || Number(row.sizeBytes) > MAX_MODEL_BYTES)) return null;
  if (row.files != null && !Array.isArray(row.files)) return null;
  const sizeBytes = typeof row.sizeBytes === 'number' ? row.sizeBytes : undefined;
  const runtime = row.runtime === 'gguf' || row.runtime === 'mlx' ? row.runtime : undefined;
  if (!identifier(model, 200) || !/^[a-z0-9][a-z0-9._-]{0,95}\/[a-z0-9][a-z0-9._-]{0,199}$/i.test(repo)) return null;
  let files: ModelLinkFile[] = [];
  if (Array.isArray(row.files)) {
    if (row.files.length > 32) return null;
    for (const entry of row.files) {
      if (!entry || typeof entry !== 'object') return null;
      const pin = entry as Record<string, unknown>;
      const path = typeof pin.path === 'string' ? pin.path : '';
      if (!pathAllowed(path, runtime) || files.some(entry => entry.path === path)) return null;
      if (pin.sha256 != null && digest(pin.sha256) === null) return null;
      if (pin.sizeBytes != null && (!Number.isSafeInteger(pin.sizeBytes) || Number(pin.sizeBytes) <= 0 || Number(pin.sizeBytes) > MAX_MODEL_BYTES)) return null;
      const sha256 = digest(pin.sha256) ?? undefined;
      const sizeBytes = typeof pin.sizeBytes === 'number' && Number.isSafeInteger(pin.sizeBytes) && pin.sizeBytes > 0
        ? pin.sizeBytes : undefined;
      files.push({ path, sha256, sizeBytes });
    }
  }
  if (row.sha256 != null && digest(row.sha256) === null) return null;
  if (files.length) {
    if (files.length > 32 || !pathAllowed(file, runtime) || !files.some(entry => entry.path === file)) return null;
    const primary = files.find(entry => entry.path === file)!;
    const sha256 = digest(row.sha256) ?? primary.sha256;
    if (row.sha256 && primary.sha256 && digest(row.sha256) !== primary.sha256) return null;
    if (sizeBytes && primary.sizeBytes && sizeBytes !== primary.sizeBytes) return null;
    const variant = typeof row.variant === 'string' && identifier(row.variant, 96) ? row.variant : undefined;
    return { model, repo, file, sha256, sizeBytes: sizeBytes ?? primary.sizeBytes, variant, runtime, files, autoStart: row.autoStart === true && !!sha256 && !!sizeBytes };
  }
  if (!pathAllowed(file, runtime)) return null;
  const sha256 = digest(row.sha256) ?? undefined;
  const variant = typeof row.variant === 'string' && identifier(row.variant, 96) ? row.variant : undefined;
  return { model, repo, file, sha256, sizeBytes, variant, runtime, autoStart: row.autoStart === true && !!sha256 && !!sizeBytes };
}

/**
 * A delivered link is offered ONCE. The record notes when it arrived and
 * whether the handoff screen has shown it. An unshown link (the app closed
 * before it rendered) still opens at the next launch; a shown one — opened,
 * dismissed, navigated away from or failed — never reopens by itself and is
 * only listed in Downloads for 24 hours.
 */
const LINK_RECORD = 'hb.pendingModelLink.v3';
export const MODEL_LINK_RECENT_MS = 24 * 60 * 60 * 1000;
type LinkRecord = { link: ModelLink; receivedAt: number; shown: boolean };

function removeLinkKeys() {
  for (const key of [LINK_RECORD, PENDING_LINK, 'hb.pendingModelLink.v1']) window.localStorage.removeItem(key);
}

function readLegacyLink(): ModelLink | null {
  for (const key of [PENDING_LINK, 'hb.pendingModelLink.v1']) {
    try {
      const raw = window.localStorage.getItem(key);
      if (raw) return parseStoredLink(JSON.parse(raw));
    } catch { /* Malformed legacy rows are dropped below. */ }
  }
  return null;
}

function readLinkRecord(now = Date.now()): LinkRecord | null {
  try {
    const raw = window.localStorage.getItem(LINK_RECORD);
    if (!raw) {
      // Older builds re-opened their saved link at every launch. It has been
      // shown already: keep it listed for a day, never auto-open it again.
      const legacy = readLegacyLink();
      removeLinkKeys();
      if (!legacy) return null;
      const record = { link: legacy, receivedAt: now, shown: true };
      window.localStorage.setItem(LINK_RECORD, JSON.stringify(record));
      return record;
    }
    const row = JSON.parse(raw) as Record<string, unknown>;
    const link = parseStoredLink(row?.link);
    const receivedAt = Number(row?.receivedAt);
    if (!link || !Number.isFinite(receivedAt) || receivedAt > now + 60_000 || now - receivedAt > MODEL_LINK_RECENT_MS) {
      removeLinkKeys();
      return null;
    }
    return { link, receivedAt, shown: row.shown === true };
  } catch { return null; }
}

/** The link to open at launch: delivered but never shown, under a day old. */
export function readPendingModelLink(): ModelLink | null {
  const record = readLinkRecord();
  return record && !record.shown ? record.link : null;
}

/** A link already shown once, still listed in Downloads (24 h max). */
export function readRecentModelLink(): ModelLink | null {
  const record = readLinkRecord();
  return record?.shown ? record.link : null;
}

/** A new delivery (unshown), or null to forget the link completely. */
export function rememberModelLink(link: ModelLink | null) {
  try {
    removeLinkKeys();
    if (link) window.localStorage.setItem(LINK_RECORD, JSON.stringify({ link, receivedAt: Date.now(), shown: false }));
  } catch { /* The current intent remains in memory when storage is unavailable. */ }
}

/** The handoff screen rendered this link: it is consumed and never reopens on its own. */
export function markModelLinkShown() {
  try {
    const record = readLinkRecord();
    if (record && !record.shown) window.localStorage.setItem(LINK_RECORD, JSON.stringify({ ...record, shown: true }));
  } catch { /* Best effort: storage may be unavailable. */ }
}

export type ChatHandoffTarget = {
  model: string;
  repo: string;
  file?: string;
  sha256?: string;
  sizeBytes?: number;
  variant?: string;
  runtime?: 'gguf' | 'mlx';
  files?: ModelLinkFile[];
  source: 'deeplink';
};

/** Map a native-delivered link into the handoff screen contract. */
export function modelLinkHandoffTarget(link: ModelLink): ChatHandoffTarget {
  const files = link.files?.length ? link.files : undefined;
  return {
    model: link.model,
    repo: link.repo,
    file: link.file,
    sha256: link.sha256,
    sizeBytes: link.sizeBytes,
    variant: link.variant,
    runtime: link.runtime,
    files,
    source: 'deeplink',
  };
}

export function modelLinkRoute(link: ModelLink | null): '/model-chat' | null {
  return link ? '/model-chat' : null;
}

export async function listenForModelLinks(onLink: (link: ModelLink) => void): Promise<() => void> {
  if (!isTauri) return () => {};
  const [{ invoke }, { listen }] = await Promise.all([import('@tauri-apps/api/core'), import('@tauri-apps/api/event')]);
  let alive = true;
  const drain = async () => {
    const link = await invoke<ModelLink | null>('model_link_drain');
    if (alive && link) onLink(link);
  };
  const un = await listen('model-link://open', () => { void drain().catch(() => {}); });
  try { await drain(); } catch (error) { alive = false; un(); throw error; }
  return () => { alive = false; un(); };
}
