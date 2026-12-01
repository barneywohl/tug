import { W4 } from "./locks-w3w4";

/** The honest check line for an IMPORTED library row (null for app downloads). */
export function importCheckLine(m: { appManaged: boolean; importCheck?: "matched" | "mismatched" | null; checked: boolean }): string | null {
  if (m.appManaged) return null;
  if (m.importCheck === "matched" && m.checked) return W4.IMPORT_CHECKED;
  if (m.importCheck === "mismatched") return W4.IMPORT_MISMATCH;
  return W4.IMPORT_NOT_CHECKED;
}
