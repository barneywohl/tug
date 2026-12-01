import { useCallback, useLayoutEffect, useRef } from "react";

/** Stable event identity, with the handler from the most recent committed UI. */
export function useCommittedCallback<Args extends unknown[], Result>(handler: (...args: Args) => Result) {
  const current = useRef(handler);
  useLayoutEffect(() => { current.current = handler; });
  return useCallback((...args: Args) => current.current(...args), []);
}
