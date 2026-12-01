import { api, modelIdentity, type Program } from '../lib/bridge';
import { nonChatModel } from '../lib/chat-model';

/** A useful destination for catalog models whose task the app cannot run. */
export function NonChatModelNotice({ program }: { program: Program }) {
  const support = nonChatModel(program);
  if (!support) return null;
  const identity = modelIdentity(program);
  const repo = /^[a-z0-9][a-z0-9._-]{0,95}\/[a-z0-9][a-z0-9._-]{0,199}$/i.test(identity) ? identity : null;
  return <section data-testid="non-chat-model" data-model-task={support.kind}>
    <h2>{support.title}</h2>
    <p className="body">{support.purpose}</p>
    <p role="status">{support.limitation}</p>
    {repo ? <>
      <p className="quiet">The model card lists its supported tools and setup instructions. Opens Hugging Face in your browser.</p>
      <button className="btn-quiet" onClick={() => { void api.openUrl(`https://huggingface.co/${repo.split('/').map(encodeURIComponent).join('/')}`); }}>View model card</button>
    </> : null}
  </section>;
}
