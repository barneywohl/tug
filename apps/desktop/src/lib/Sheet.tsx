import { useEffect, useRef, type ReactNode } from "react";

/** Native modal focus handling, Escape, and focus restoration. */
export function Sheet({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current!;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialog.showModal();
    return () => {
      dialog.close();
      opener?.focus();
    };
  }, []);
  return <dialog ref={ref} className="app-dialog" aria-label={title} onCancel={(event) => { event.preventDefault(); onClose(); }}>
    {children}
  </dialog>;
}
