import { modelIdentityAppearance, type ModelIdentityData } from '../lib/model-identity';
import './model-identity.css';

/** Decorative square. The adjacent model name and publisher remain readable text. */
export function ModelIdentity({ model }: { model: ModelIdentityData }) {
  const { publisher, family, initials } = modelIdentityAppearance(model);
  return <span className="model-avatar hb-model-avatar" data-model-publisher={publisher} data-model-family={family} aria-hidden="true">{initials}</span>;
}
