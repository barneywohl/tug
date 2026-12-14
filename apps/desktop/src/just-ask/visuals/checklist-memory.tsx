import {createContext, useContext, useMemo, type ReactNode} from 'react';

// A cache belongs to one mounted chat generation. Keys are immutable answer
// objects, never message text or reusable row numbers. Values contain bits only.
type Progress = WeakMap<object, Map<number, readonly boolean[]>>;
const Pane = createContext<{key:string; progress:Progress} | null>(null);
const Reply = createContext<{answer:object; progress:Progress} | null>(null);

export function ChecklistPane({conversation, generation, children}: {
  conversation:string; generation:number; children:ReactNode;
}) {
  const pane = useMemo(() => ({
    key: JSON.stringify([conversation, generation]), progress: new WeakMap() as Progress,
  }), [conversation, generation]);
  return <Pane.Provider value={pane}>{children}</Pane.Provider>;
}

export function ChecklistReply({answer, runId, children}: {
  answer:object; runId:string; children:ReactNode;
}) {
  const pane = useContext(Pane);
  const value = useMemo(() => pane && {answer, progress:pane.progress}, [answer,pane]);
  return <Reply.Provider key={JSON.stringify([pane?.key,runId])} value={value}>{children}</Reply.Provider>;
}

export function useChecklistMemory(index:number) {
  const scope = useContext(Reply);
  if (!scope) return;
  const {progress,answer} = scope;
  return {
    read: () => progress.get(answer)?.get(index),
    write(bits:readonly boolean[] | null) {
      const slots = progress.get(answer) ?? new Map<number, readonly boolean[]>();
      if (bits) slots.set(index,bits);
      else slots.delete(index);
      if (slots.size) progress.set(answer,slots);
      else progress.delete(answer);
    },
  };
}
