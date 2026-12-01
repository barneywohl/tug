import { invoke as nativeInvoke, type InvokeArgs, type InvokeOptions } from "@tauri-apps/api/core";
import { isCredentialField, redactCredentialFields, redactSecrets, SECRET_NOTICE } from "./guard";

export * from "@tauri-apps/api/core";

function approvalData(command: string, path: string[], args: InvokeArgs): boolean {
  const field = (...expected: string[]) => path.length === expected.length && path.every((part, i) => part === expected[i]);
  if (command === "gateway_add_api_key" && field("input", "key")) return true;
  if (command === "automode_add_key" && field("key")) return true;
  if (command === "tug_telegram_connect" && field("token")) return true;
  if ((command === "tug_cleanup_trash" || command === "tug_cleanup_restore") && field("token")) return true;
  if (command === "team_request" && field("request", "channel", "token") && args && !Array.isArray(args) && "request" in args) {
    const request = args.request as { operation?: string; channel?: { operation?: string } } | undefined;
    return request?.operation === "telegram" && request.channel?.operation === "save_bot";
  }
  return false;
}

/** Keep user text out of the WebView-to-native message, before serialization. */
export function allowsNativeArguments(command: string, args: InvokeArgs): boolean {
  const safe = (value: unknown, path: string[]): boolean => {
    if (approvalData(command, path, args)) return true;
    const key = path.at(-1);
    if (value != null && value !== "" && key !== undefined && isCredentialField(key)) return false;
    if (typeof value === "string") return redactCredentialFields(value) === value;
    if (Array.isArray(value)) return value.every((item, index) => safe(item, [...path, String(index)]));
    // Native Channels, typed arrays and binary attachment payloads use Tauri's
    // own type-specific encoding and are checked by their receiving commands.
    if (value && typeof value === "object" &&
        (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null)) {
      return Object.entries(value).every(([key, child]) => redactSecrets(key) === key && safe(child, [...path, key]));
    }
    return true;
  };
  return safe(args, []);
}

export function invoke<T>(command: string, args?: InvokeArgs, options?: InvokeOptions): Promise<T> {
  if (args && !allowsNativeArguments(command, args)) return Promise.reject(SECRET_NOTICE);
  return nativeInvoke<T>(command, args, options);
}
