import { Component, Suspense, createElement, lazy, useState, type ComponentType, type ComponentProps, type LazyExoticComponent, type ReactNode } from "react";
import { RetryButton } from "../components/RetryButton";

class PageError extends Component<{ children: ReactNode; onRetry: () => void }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  render() {
    return this.state.failed ? <div className="page"><p role="alert">Couldn’t load this page.</p><RetryButton onRetry={this.props.onRetry}/></div> : this.props.children;
  }
}

/** Imports code only. Native reads and screen effects start after navigation. */
export function deferredPage<C extends ComponentType<any>>(importPage: () => Promise<{ default: C }>) {
  type Props = ComponentProps<C>;
  let pending: Promise<{ default: C }> | null = null;
  let resolved: C | null = null;
  const load = () => {
    if (pending) return pending;
    const current = Promise.resolve().then(importPage).then(module => {
      resolved = module.default;
      return module;
    });
    pending = current;
    void current.catch(() => { if (pending === current) pending = null; });
    return current;
  };
  // Retain one lazy identity across cold mounts. Already-warm remounts render
  // the resolved component synchronously, without flashing a loading fallback.
  let sharedLazy = lazy(load);
  type PageType = C | LazyExoticComponent<C>;
  function DeferredPage(props: Props) {
    const [Page, setPage] = useState<PageType>(() => resolved ?? sharedLazy);
    const [attempt, setAttempt] = useState(0);
    const retry = () => {
      sharedLazy = lazy(load);
      setPage(() => sharedLazy);
      setAttempt(value => value + 1);
    };
    return <PageError key={attempt} onRetry={retry}>
      <Suspense fallback={<div className="page" aria-busy="true"/>}>{createElement(Page as ComponentType<Props>, props)}</Suspense>
    </PageError>;
  }
  return { Page: DeferredPage, warm: () => { void load().catch(() => {}); } };
}
