/**
 * Turn a native network error (net.rs `NetError` text) into what failed and
 * what to do next. The native text never carries URLs, credentials or
 * certificate paths (net.rs `request_error`), only host, route and a reason.
 *
 *   "unreachable: <step> at <host> (<direct|proxy h:p>): <reason>"
 *   "timeout" · "status <code>" · anything else
 */
export type NetFailure = {
  kind: "proxy" | "certificate" | "offline" | "dns" | "timeout" | "busy" | "server" | "unknown";
  /** What failed, in one sentence. */
  what: string;
  /** The next step, in one sentence. */
  next: string;
};

function proxyOf(error: string): string | null {
  const match = /\(proxy ([^)]+)\)/.exec(error);
  return match ? match[1] : null;
}

export function describeNetFailure(error: string | null | undefined, offline = false): NetFailure {
  const text = String(error ?? "");
  const lower = text.toLowerCase();
  const proxy = proxyOf(text);
  if (lower.includes("proxy authentication required")) {
    return { kind: "proxy", what: `Your network proxy${proxy ? ` (${proxy})` : ""} asked for a sign-in, so the catalog couldn’t be reached.`,
      next: "Add the proxy’s user name and password to your HTTPS_PROXY setting, or try another network." };
  }
  if (lower.includes("tunnel")) {
    return { kind: "proxy", what: `Your network proxy${proxy ? ` (${proxy})` : ""} refused the connection to The Hugging Bay.`,
      next: "Check that the proxy allows huggingbay.xyz, or try another network." };
  }
  if (lower.includes("certificate")) {
    return { kind: "certificate", what: "This network’s security certificate isn’t trusted on this computer.",
      next: "If your work network inspects secure traffic, ask IT to install its certificate on this computer, then try again." };
  }
  if (offline) {
    return { kind: "offline", what: "This computer looks offline.", next: "Connect to the internet, then try again." };
  }
  if (lower.includes("dns lookup failed")) {
    return { kind: "dns", what: "The Hugging Bay’s address couldn’t be looked up.", next: "Check your internet connection, then try again." };
  }
  if (lower === "timeout" || lower.endsWith(": timeout")) {
    return { kind: "timeout", what: "The catalog took too long to answer.", next: "Try again in a moment." };
  }
  const status = /status (\d{3})/.exec(lower);
  if (status && ["429", "503"].includes(status[1])) {
    return { kind: "busy", what: "The Hugging Bay is busy right now.", next: "Try again in a minute." };
  }
  if (status && status[1].startsWith("5")) {
    return { kind: "server", what: `The Hugging Bay server had a problem (error ${status[1]}).`, next: "Try again in a few minutes." };
  }
  if (lower.includes("connection refused") || lower.includes("connection failed") || lower.includes("tls handshake")) {
    return { kind: "unknown", what: `The connection to The Hugging Bay failed${proxy ? ` through your proxy (${proxy})` : ""}.`,
      next: "Check your internet connection or proxy settings, then try again." };
  }
  return { kind: "unknown", what: "The catalog did not answer.", next: "Try again in a moment." };
}
