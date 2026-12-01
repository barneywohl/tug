// R-7 still rejects unimplemented shortcut copy. These two render sites derive
// their hints from the same resolved registry used by the keyboard handler.
const formatter = 'return [chord.mod ? (mac ? "⌘" : "Ctrl") : "", chord.alt ? (mac ? "⌥" : "Alt") : "", chord.shift ? (mac ? "⇧" : "Shift") : "", chord.key.length === 1 ? chord.key.toUpperCase() : chord.key].filter(Boolean).join(mac ? "" : "+");';
export function stripBoundShortcutHints(relativeFile, line) {
  if (relativeFile === 'lib/keybindings.ts' && line.trim() === formatter) return '';
  // Settings search: `/` focuses the search box (SettingsShell onKeyDown; settings.test.tsx "keyboard").
  if (relativeFile === 'settings/SettingsShell.tsx' && line.trim() === '<kbd aria-hidden="true">/</kbd>') return '';
  // Team worklist: arrow keys move and expand rows (TeamWorklist onKeyDown; worklist keyboard tests).
  if (relativeFile === 'team/TeamWorklist.tsx' && line.trim() === '{compact && <p className="team-sidebar-kbd" aria-hidden="true"><kbd>↑</kbd><kbd>↓</kbd> move · <kbd>←</kbd><kbd>→</kbd> expand</p>}') return '';
  // Compare answers: Option+Enter is handled by JustAsk's onKeyDownCapture (event.altKey; p1b-thread TT-23 test).
  if (relativeFile === 'just-ask/JustAsk.tsx') return line
    .replace('title="Option+Enter in the message box"', '')
    .replace('<kbd aria-hidden="true">{mac ? "⌥ Enter" : "Alt+Enter"}</kbd>', '');
  // Inline Compare uses the form's Ctrl/Meta+Enter capture to submit all recipients.
  if (relativeFile === 'just-ask/ComposerCompare.tsx') return line
    .replace('Cmd/Ctrl+Enter to ask all.', '')
    // The usual-pick span has the same Ctrl/Meta+Enter handler (JustAsk; tug-picks shortcut test).
    .replace('<span className="compare-usual-key">Cmd/Ctrl+Enter</span>', '')
    .replace('<span className="compare-usual-key">{onMac() ? "⌘ Enter" : "Ctrl+Enter"}</span>', '');
  // Model rows use matchesChord with the same mod+number chord shown here.
  if (relativeFile === 'team/TeamModelPicker.tsx') return line
    // Ctrl digits are owned by the picker's ctrlKey handler and its numbers test.
    .replace('Ctrl+1 through Ctrl+9 choose a model. Arrow keys move between accounts and thinking.', '')
    .replace('<kbd>Ctrl+{i + 1}</kbd>', '')
    .replace('<kbd>{i < 9 ? chordDisplayLabel({ mod: true, key: String(i + 1) }, /Mac|iPhone|iPad/.test(navigator.platform)) : ""}</kbd>', '');
  // Next that needs you: Command-J is handled by tasks/next-needs-you.ts (isNextChord; next-needs-you test).
  if (relativeFile === 'tasks/TasksPage.tsx') return line.replace("title={name === 'Needs you' ? 'Next that needs you (⌘J)' : undefined}", '');
  // Menu bar quick ask: Cmd+Shift+Space is registered by src-tauri/src/quick_ask.rs (SHORTCUT_DISPLAY; desk-0268-fable test keeps the copy in step).
  if (relativeFile === 'one-minute/OmRest.tsx') return line.replace(/Cmd\+Shift\+Space/g, '');
  // Workspace hints come from workspace/shortcuts.ts, the same registry used by the capture handler (workspace palette and shortcuts tests).
  if (relativeFile === 'components/CommandPalette.tsx') line = line.replace('{item.shortcut && <kbd>{item.shortcut}</kbd>}', '');
  if (relativeFile !== 'components/CommandPalette.tsx') return line;
  return line
    // Shortcut help displays the same resolved bindings and workspace registry.
    .replace('<kbd>{chordDisplayLabel(bindings["commandPalette.toggle"], os === "macos")}</kbd>', '')
    .replace('<kbd>{item.shortcut || chordDisplayLabel(bindings[item.id as PaletteCommandId], os === "macos")}</kbd>', '')
    .replace('<kbd>{chordDisplayLabel(chord, os === "macos")}</kbd>', '')
    // Tabs palette combines workspace and resolved registry hints, with an explicit unbound label.
    .replace('<kbd>{item.shortcut || (item.id in bindings ? chordDisplayLabel(bindings[item.id as PaletteCommandId], os === "macos") : "") || "No shortcut"}</kbd>', '')
    .replace('<kbd>{chordDisplayLabel(bindings[item.id as PaletteCommandId], os === "macos")}</kbd>', '')
    // Unbound entries show the resolved palette chord, followed by Enter.
    .replace('{<kbd>{item.id in bindings && bindings[item.id as PaletteCommandId].key ? chordDisplayLabel(bindings[item.id as PaletteCommandId], os === "macos") : `${chordDisplayLabel(bindings["commandPalette.toggle"], os === "macos")} · Enter`}</kbd>}', '');
}
