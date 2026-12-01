/**
 * (42–43) [LOCKED Winner 2026-09-30] plain lines for the download errors the core reports as
 * codes / raw reasons. Anything not listed keeps the raw reason (unlocked, flagged).
 */
export const DOWNLOAD_ERROR_LINES = {
  noUrl: "There’s no download link for that model.",
  server: (code: string) => `The download failed because the server sent an error (code ${code}).`,
  write: "The file couldn’t be saved on this device.",
  timeout: "The download took too long, so it was stopped.",
} as const;

export function downloadRetryNote(raw: string | null | undefined): string | null {
  const match = String(raw ?? '').match(/^HTTP (\d{3}) from ([a-z0-9.:-]+); retrying in (\d+) seconds \(retry (\d+) of 3\)$/i);
  return match ? `${match[2]} is busy (HTTP ${match[1]}). Waiting ${match[3]} seconds before automatic retry ${match[4]} of 3. You can cancel while waiting.` : null;
}

/** The core retains a safe host and the server's Retry-After, never signed URLs. */
export function downloadServiceHold(raw: string | null | undefined): { what: string; next: string } | null {
  const status = String(raw ?? '').match(/\b(?:server answered|status|HTTP(?: error)?)\s+(\d{3})\b/i)?.[1];
  const host = String(raw ?? '').match(/\bfrom ([a-z0-9.:-]+)(?:;|$)/i)?.[1];
  const wait = String(raw ?? '').match(/; retry after (\d+) seconds\b/i)?.[1];
  if (status === '429') return {
    what: `${host || 'The download service'} is limiting requests (HTTP 429).`,
    next: `${wait ? `The service asked for a wait of ${wait} seconds before another attempt.` : 'Wait a minute before trying again. No retry time is available here.'} Your partial file is kept. You can also add a model file you already have in Library.`,
  };
  if (status?.startsWith('5')) return {
    what: DOWNLOAD_ERROR_LINES.server(status),
    next: `${host ? `The response came from ${host}. ` : ''}${wait ? `The service asked for a wait of ${wait} seconds.` : 'Try again in a few minutes.'} You can also add a model file you already have in Library.`,
  };
  return null;
}

export function plainDownloadError(raw: string | null | undefined): string | null {
  if (raw == null) return null;
  const r = String(raw).replace(/^Error:\s*/, "").trim();
  if (r === "no_download_url") return DOWNLOAD_ERROR_LINES.noUrl;
  const hold = downloadServiceHold(r);
  if (hold && /\b429\b/.test(r)) return hold.what;
  const m = r.match(/^(?:server answered|status) (\d{3})\b/);
  if (m) return DOWNLOAD_ERROR_LINES.server(m[1]);
  if (/^couldn[’']t (?:open|write|save) the file\b/.test(r)) return DOWNLOAD_ERROR_LINES.write;
  if (r === "timeout") return DOWNLOAD_ERROR_LINES.timeout;
  return r;
}
