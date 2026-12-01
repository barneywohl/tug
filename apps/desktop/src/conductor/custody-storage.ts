import { isCredentialField, redactCredentialFields, redactSecrets } from "./guard";

/** Text may already have been serialized by the caller. Preserve safe bytes. */
export function redactStoredText(text: string): string {
  return redactCredentialFields(text) as string;
}

const installed = new WeakSet<object>();

function credentialKey(key: string): boolean {
  return redactSecrets(key) !== key || key.split(/[.:]/).some(isCredentialField);
}

/** Set up each renderer realm before any screen or session can save a draft. */
export function installStorageCustody(
  storagePrototype: Pick<Storage, "setItem">,
  stores: ReadonlyArray<() => Storage>,
): void {
  if (installed.has(storagePrototype)) return;
  const put = storagePrototype.setItem;
  storagePrototype.setItem = function (this: Storage, key: string, value: string) {
    const name = String(key);
    if (credentialKey(name)) {
      this.removeItem(name);
      return;
    }
    put.call(this, name, redactStoredText(String(value)));
  };
  installed.add(storagePrototype);
  for (const getStore of stores) {
    try {
      const store = getStore();
      // Snapshot the keys first since the migration can remove unsafe keys.
      const keys = Array.from({ length: store.length }, (_, index) => store.key(index));
      for (const key of keys) {
        if (key === null) continue;
        const old = store.getItem(key);
        if (old === null) continue;
        if (credentialKey(key)) {
          store.removeItem(key);
          continue;
        }
        try {
          const safe = redactStoredText(old);
          if (safe !== old) put.call(store, key, safe);
        } catch {
          // A legacy value that cannot be safely rewritten must not remain
          // readable, and cannot prevent the rest of this store from migrating.
          store.removeItem(key);
        }
      }
    } catch { /* Storage can be unavailable, including on preview pages. */ }
  }
}
