/** Desktop model squares follow the website model avatar conventions.
 * Match the actual repository owner; a conversion named Qwen is not published by Qwen.
 * Colours live in components/model-identity.css and never change the app palette.
 */
export interface ModelIdentityData {
  owner?: string | null;
  repo?: string | null;
  name?: string | null;
  task?: string | null;
}

const PUBLISHERS: Readonly<Record<string, string>> = Object.freeze({
  qwen: 'qwen', qwenlm: 'qwen', google: 'google', 'meta-llama': 'meta', meta: 'meta', facebook: 'meta',
  mistralai: 'mistral', microsoft: 'microsoft', 'deepseek-ai': 'deepseek', openai: 'openai', 'openai-community': 'openai',
  nvidia: 'nvidia', ibm: 'ibm', 'ibm-granite': 'ibm', apple: 'apple', baai: 'baai',
  'sentence-transformers': 'sentence-transformers', salesforce: 'salesforce', 'alibaba-nlp': 'alibaba',
  'mixedbread-ai': 'mixedbread', amazon: 'amazon', 'amazon-science': 'amazon', stabilityai: 'stability',
  'black-forest-labs': 'black-forest', cohere: 'cohere', cohereforai: 'cohere', huggingfacetb: 'huggingface',
});

function taskFamily(task: string) {
  if (/^(?:code|coding|code-generation|text-to-code)$/.test(task)) return 'code';
  if (/^(?:audio(?:-|$)|zero-shot-audio|text-to-(?:speech|audio|music)|automatic-speech-recognition|speech(?:-|$)|speaker(?:-|$)|voice-activity-detection)/.test(task)) return 'audio';
  if (/^(?:image(?:-|$)|vision$|video(?:-|$)|text-to-(?:image|video)|zero-shot-(?:image|object)|unconditional-image-generation|object-detection|keypoint-detection|depth-estimation|mask-generation|visual-question-answering|document-question-answering|any-to-any)/.test(task)) return 'vision';
  if (/^(?:feature-extraction|sentence-similarity|text-ranking|text-embeddings?|embeddings?|rerank(?:ing|er)?|search)$/.test(task)) return 'search';
  if (/^(?:text-generation|text2text-generation|conversational|chat|instruction|encoder|text-classification|zero-shot-classification|token-classification|fill-mask|question-answering|summarization|translation|text|llm)$/.test(task)) return 'text';
  return 'other';
}

export function modelIdentityAppearance(model: ModelIdentityData) {
  const owner = model.owner?.trim() || (model.repo?.includes('/') ? model.repo.split('/')[0].trim() : '') || '';
  const key = owner.toLowerCase();
  return {
    publisher: Object.prototype.hasOwnProperty.call(PUBLISHERS, key) ? PUBLISHERS[key] : undefined,
    family: taskFamily(model.task?.trim().toLowerCase() || ''),
    initials: (owner || model.name || '').replace(/[^a-z0-9]/gi, '').slice(0, 2).toUpperCase() || '?',
  };
}
