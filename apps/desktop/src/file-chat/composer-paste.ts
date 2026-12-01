/** File items are a fallback for WebViews that omit clipboardData.files. */
export function transferFiles(data: Pick<DataTransfer, "files" | "items">): File[] {
  const files = Array.from(data.files ?? []);
  return files.length ? files : Array.from(data.items ?? []).filter(item => item.kind === "file").map(item => item.getAsFile()).filter((file): file is File => file !== null);
}

/** Keep the accompanying text at the selection when pasting files and text. */
export function insertPastedText(draft: string, text: string, start: number, end: number) {
  return draft.slice(0, start) + text + draft.slice(end);
}
