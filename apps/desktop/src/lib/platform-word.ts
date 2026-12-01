/**
 * The machine's name in plain words: "this Mac" on a Mac, "this computer" on
 * Windows and Linux. Only a Windows or Linux web view counts as "not a Mac", so
 * tests and review fixtures keep the Mac wording.
 */
export function onMac(agent = typeof navigator === "undefined" ? "" : navigator.userAgent): boolean {
  return !/Windows|Linux|X11|CrOS/.test(agent);
}

export function thisMac(agent?: string): "this Mac" | "this computer" {
  return onMac(agent) ? "this Mac" : "this computer";
}

export function ThisMac(agent?: string): "This Mac" | "This computer" {
  return onMac(agent) ? "This Mac" : "This computer";
}

/** Where saved keys live, in plain words: Keychain on a Mac, secure storage elsewhere. */
export function keyStore(agent?: string): "Keychain" | "secure storage" {
  return onMac(agent) ? "Keychain" : "secure storage";
}

const ua = (agent?: string) => agent ?? (typeof navigator === "undefined" ? "" : navigator.userAgent);

/** A Windows web view. Team subscription sign-ins are not available there yet, so those controls stay hidden (desk-0298). */
export function onWindows(agent?: string): boolean {
  return /Windows/.test(ua(agent));
}

/** The one true line Windows shows where the subscription sign-in buttons would be. */
export const WINDOWS_SIGNINS_LINE = "Subscription sign-ins are not available on Windows yet. You can add an API key instead.";

/** The button that opens a saved file's folder: Finder on a Mac, Explorer on Windows, Files on Linux. */
export function revealIn(agent?: string): "Show in Finder" | "Show in Explorer" | "Show in Files" {
  return onMac(agent) ? "Show in Finder" : /Windows/.test(ua(agent)) ? "Show in Explorer" : "Show in Files";
}

/**
 * Tug's own copy says "this Mac" and "Finder". On Windows and Linux this rewrites those words to the same names
 * thisMac() and revealIn() use, so one string reads right everywhere. A Mac (and tests) gets the text unchanged.
 */
export function machineWords(text: string, agent?: string): string {
  if (onMac(agent) || !/Mac\b|Finder/.test(text)) return text;
  const win = /Windows/.test(ua(agent)), files = win ? "Explorer" : "Files";
  return text
    .replace(/\b(Show|Reveal)( the copy)? in Finder\b/g, (_m, verb: string, copy = "") => `${verb}${copy} in ${files}`)
    .replace(/\bFinder’s Trash\b/g, win ? "the Recycle Bin" : "the Trash")
    .replace(/\bFinder\b/g, win ? "File Explorer" : "Files")
    .replace(/\bthis Mac\b/g, "this computer")
    .replace(/\bThis Mac\b/g, "This computer")
    .replace(/\bThe Mac is\b/g, "This computer is")
    .replace(/\b(your|my) Mac\b/g, "$1 computer")
    .replace(/\bleaves the Mac\b/g, "leaves this computer");
}
