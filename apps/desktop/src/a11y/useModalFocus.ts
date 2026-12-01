import { useEffect, useRef, type RefObject } from 'react';

const FOCUSABLE = 'a[href],button,input:not([type="hidden"]),select,textarea,summary,iframe,[contenteditable="true"],[tabindex]';
const modals: HTMLElement[] = [];
const inertCounts = new Map<Element, { count: number; previous: boolean }>();
function isolate(root: HTMLElement) {
  const outside: Element[] = [];
  for (let node: Element = root; node.parentElement; node = node.parentElement) {
    for (const sibling of node.parentElement.children) {
      if (sibling === node || ['SCRIPT', 'STYLE', 'LINK'].includes(sibling.tagName)) continue;
      const state = inertCounts.get(sibling) ?? { count: 0, previous: sibling.hasAttribute('inert') };
      state.count++; inertCounts.set(sibling, state); sibling.setAttribute('inert', ''); outside.push(sibling);
    }
    if (node.parentElement === document.body) break;
  }
  return () => outside.forEach(sibling => {
    const state = inertCounts.get(sibling)!;
    if (--state.count === 0) { if (!state.previous) sibling.removeAttribute('inert'); inertCounts.delete(sibling); }
  });
}

/** Visible, enabled tab stops in DOM order, including embedded previews. */
export function tabbables(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(el => {
    if ((el.tabIndex < 0 && !(el.matches('[contenteditable="true"]') && !el.hasAttribute('tabindex'))) || el.matches(':disabled') || el.closest('[hidden],[inert]')) return false;
    for (let node: HTMLElement | null = el; node && node !== root; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') return false;
      if (node instanceof HTMLDetailsElement && !node.open && !node.querySelector(':scope > summary')?.contains(el)) return false;
    }
    return true;
  });
}

function restoreFocus(opener: HTMLElement) {
  if (!opener.matches(':disabled')) { opener.focus(); return; }
  // A replay can finish after the canvas closes. Restore only while focus is still unclaimed.
  const stop = () => { observer.disconnect(); window.clearTimeout(timer); document.removeEventListener('focusin', stop); };
  const observer = new MutationObserver(() => {
    if (!opener.isConnected) { stop(); return; }
    if (opener.matches(':disabled')) return;
    const unclaimed = document.activeElement === document.body;
    stop(); if (unclaimed) opener.focus();
  });
  observer.observe(opener, { attributes: true, attributeFilter: ['disabled'] });
  document.addEventListener('focusin', stop);
  const timer = window.setTimeout(stop, 30_000);
}

type ModalOptions = { enabled?: boolean; onEscape?: () => void; initialFocus?: boolean; returnFocus?: RefObject<HTMLElement>; trapTab?: boolean };

/** Only the top modal owns focus. Restore its opener after removing the trap. */
export function useModalFocus(dialog: RefObject<HTMLElement>, { enabled = true, onEscape, initialFocus = true, returnFocus, trapTab = true }: ModalOptions = {}) {
  const escape = useRef(onEscape); escape.current = onEscape;
  useEffect(() => {
    const root = dialog.current;
    if (!enabled || !root) return;
    const opener = returnFocus?.current ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    const previousTabIndex = root.getAttribute('tabindex');
    if (previousTabIndex === null) root.tabIndex = -1;
    modals.push(root);
    const release = isolate(root);
    const isTop = () => modals[modals.length - 1] === root;
    const focusFirst = () => (tabbables(root)[0] ?? root).focus();
    if (initialFocus && !root.contains(document.activeElement)) focusFirst();
    const onFocus = (event: FocusEvent) => {
      if (isTop() && event.target instanceof Node && !root.contains(event.target)) focusFirst();
    };
    const onKey = (event: KeyboardEvent) => {
      if (!isTop()) return;
      if (event.key === 'Escape' && escape.current && !event.isComposing) {
        event.preventDefault(); event.stopPropagation(); escape.current(); return;
      }
      if (event.key !== 'Tab' || !trapTab) return;
      const items = tabbables(root), first = items[0], last = items[items.length - 1], at = document.activeElement;
      if (!items.length) { event.preventDefault(); root.focus(); }
      else if (!root.contains(at) || at === root) { event.preventDefault(); (event.shiftKey ? last : first).focus(); }
      else if (event.shiftKey && at === first) { event.preventDefault(); last.focus(); }
      else if (!event.shiftKey && at === last) { event.preventDefault(); first.focus(); }
    };
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('focusin', onFocus, true);
    return () => {
      const wasTop = isTop();
      modals.splice(modals.lastIndexOf(root), 1);
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('focusin', onFocus, true);
      release();
      if (previousTabIndex === null) root.removeAttribute('tabindex');
      if (wasTop && opener?.isConnected) restoreFocus(opener);
    };
  }, [dialog, enabled, initialFocus, returnFocus, trapTab]);
}
