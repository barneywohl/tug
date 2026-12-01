import { useRef, type HTMLAttributes, type RefObject } from 'react';
import { useModalFocus } from './useModalFocus';

/** Focus entry, keyboard containment, dismissal, and return to the opener. */
export function FocusedDialog({ onClose, children, returnFocus, ...props }: HTMLAttributes<HTMLDivElement> & { onClose: () => void; returnFocus?: RefObject<HTMLElement> }) {
  const root = useRef<HTMLDivElement>(null);
  useModalFocus(root, { onEscape: onClose, returnFocus });
  return <div {...props} ref={root} role={props.role ?? "dialog"} aria-modal="true" tabIndex={-1}>{children}</div>;
}
