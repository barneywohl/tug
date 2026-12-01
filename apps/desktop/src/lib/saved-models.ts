import { useSyncExternalStore } from 'react';
import type { Program } from './bridge';

const key = 'hb:saved-models:v1';
const changed = 'hb:saved-models-changed';
const read = () => { try { return localStorage.getItem(key) ?? '[]'; } catch { return '[]'; } };
const subscribe = (listener: () => void) => {
  window.addEventListener(changed, listener);
  window.addEventListener('storage', listener);
  return () => { window.removeEventListener(changed, listener); window.removeEventListener('storage', listener); };
};
function parse(value: string): Program[] {
  try { const rows = JSON.parse(value); return Array.isArray(rows) ? rows.filter(row => row && typeof row.id === 'string' && typeof row.repo === 'string' && typeof row.name === 'string') : []; } catch { return []; }
}
export function useSavedModels() { return parse(useSyncExternalStore(subscribe, read, () => '[]')); }
export function toggleSavedModel(program: Program) {
  const rows = parse(read());
  try {
    localStorage.setItem(key, JSON.stringify(rows.some(row => row.id === program.id) ? rows.filter(row => row.id !== program.id) : [...rows, program]));
  } catch { return false; }
  window.dispatchEvent(new Event(changed));
  return true;
}
