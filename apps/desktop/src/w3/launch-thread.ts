/**
 * Which saved chat Chat opens on (fable-app-deep-eval 18). An interrupted reply always comes back.
 * Library › Chat (a model was asked for) starts empty: the last saved chat may be a long Tug thread
 * that is already over the new model's context. It stays one click away in the chat list.
 */
let applied: string | null = null;
export function launchThread<T>(opts: { last: T | null; interrupted: T | null; requestedModelId?: string | null }): T | null {
  if (opts.interrupted) return opts.interrupted;
  // Once per request: later visits to Chat in this session open the last chat as before.
  if (!opts.requestedModelId || opts.requestedModelId === applied) return opts.last;
  applied = opts.requestedModelId;
  return null;
}
export function __resetLaunchThreadForTest() { applied = null; }
