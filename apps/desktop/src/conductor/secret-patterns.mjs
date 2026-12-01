// The policy file also ships with the native bridge and Team helper.
import rules from '../../src-tauri/src/credential-rules.json' with { type: 'json' };

import { createCredentialPolicy } from "./credential-policy.mjs";

export const { REDACTED, SECRET_NOTICE, redactSecrets, containsSecret, redactCredentialFields,
  isCredentialField, asksForCredential, questionRequestsCredential } = createCredentialPolicy(rules);

export function isolatedCredentialPolicy() {
  return `(${createCredentialPolicy.toString()})(${JSON.stringify(rules)}).redactCredentialFields`;
}
