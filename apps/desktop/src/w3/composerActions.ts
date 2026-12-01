import type { FileSummary } from "../file-chat/api";
export type ComposerCommand = { name: "new" | "model" | "clear" | "system"; argument: string };
export function composerCommand(text: string): ComposerCommand | null {
  const match = text.trim().match(/^\/(new|model|clear|system)(?:\s+([\s\S]*))?$/);
  return match ? { name: match[1] as ComposerCommand["name"], argument: match[2]?.trim() ?? "" } : null;
}
export function fileMention(name: string) { return /\s/.test(name) ? `@"${name}"` : `@${name}`; }
/** Mirror native mention matching so capability checks use the same files. */
export function mentionedFiles(text: string, files: FileSummary[]): FileSummary[] {
  return files.filter(file => {
    if (text.includes(`@"${file.name}"`)) return true;
    const mention = `@${file.name}`;
    let start = text.indexOf(mention);
    while (start !== -1) {
      const after = text.slice(start + mention.length);
      // A sentence-ending dot is punctuation, while .backup extends the filename.
      if (!after || /^(?:[\s,:;?!)]|\.(?:$|[\s,:;?!)]))/.test(after)) return true;
      start = text.indexOf(mention, start + 1);
    }
    return false;
  });
}
export function referencedFiles(text: string, files: FileSummary[]): FileSummary[] {
  const selected = mentionedFiles(text, files);
  return selected.length ? selected : files;
}
/** 0.2.116 respin (external review P1): files stay attached to a Tug conversation, and every later message used to
 * send all of them, so a new PDF was answered from an older text file. Without an @mention, a message is for the
 * files attached since the last send; with none new, it keeps all of them (follow-up questions still see the file). */
export function filesForSend(text: string, files: FileSummary[], sent: ReadonlySet<string>): FileSummary[] {
  const selected = mentionedFiles(text, files);
  if (selected.length) return selected;
  const fresh = files.filter(file => !sent.has(file.id));
  return fresh.length ? fresh : files;
}
/** The native side picks a conversation's files by @mention only: name the chosen files when they are not all of them. */
export function scopeMentions(text: string, chosen: FileSummary[], files: FileSummary[]): string {
  return chosen.length && chosen.length < files.length && !mentionedFiles(text, files).length ? chosen.map(file => fileMention(file.name)).join(" ") : "";
}
export function mentionSuggestions(text: string, files: FileSummary[]): FileSummary[] {
  const query = text.match(/(?:^|\s)@([^@\n"]*)$/)?.[1];
  return query === undefined ? [] : files.filter(file => file.name.toLowerCase().includes(query.toLowerCase())).slice(0, 6);
}
export function insertFileMention(text: string, name: string) {
  const mention = `${fileMention(name)} `;
  return /(?:^|\s)@[^@\n"]*$/.test(text) ? text.replace(/@[^@\n"]*$/, mention) : `${text}${text && !/\s$/.test(text) ? " " : ""}${mention}`;
}
