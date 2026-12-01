export function createCredentialPolicy(rules) {
  const REDACTED = rules.redacted;
  const SECRET_NOTICE = rules.notice;
  const compiled = Object.fromEntries(Object.entries(rules)
    .filter(([key]) => !['tokens', 'redacted', 'notice'].includes(key))
    .map(([key, pattern]) => [key, new RegExp(pattern, 'gi')]));
  const tokens = rules.tokens.map(pattern => new RegExp(pattern, 'gi'));
  const test = (key, text) => { const pattern = compiled[key]; pattern.lastIndex = 0; return pattern.test(text); };
  const matches = (key, text, predicate) => {
    const pattern = compiled[key];
    pattern.lastIndex = 0;
    for (const match of text.matchAll(pattern)) {
      if (predicate(text.slice(match.index + match[0].length), match[1])) return true;
    }
    return false;
  };
  const supplied = rest => !!rest.trim() && rest.trim() !== '?';
  const questionRequestsCredential = text => test('questionOnly', text) ||
    matches('questionPrompt', text, (rest, qualifier) => !test('prose', rest) && !test('questionHelp', qualifier));
  const isCredentialField = key => test('field', key);
  const generation = new RegExp(String.raw`^\s*(?:hey tug[,!:]?\s+)?(?:please\s+)?(?:(?:can|could|would|will)\s+you\s+)?(?:generate|make|create|invent|pick|choose|suggest)\s+(?:(?:me|us|for me)\s+)?(?:(?:a|an|new|random|strong|secure|unique|fresh)\s+){0,4}${rules.label}\b(?![ -](?:manager|reset|policy|field|screen|hint|prompt|guide|rules?|requirements?)\b)`, 'i');
  const asksForCredential = text => generation.test(text);

  function redactSecrets(text) {
    let safe = text || '';
    // Drop the entire field for labeled secrets, which can be multiword,
    // span lines or repeat without their label elsewhere in the same field.
    const probe = safe.replace(/(?:\*{1,3}|_{2,3})([\p{L}][\p{L} _-]{0,48})(?:\*{1,3}|_{2,3})/gu, '$1')
      .replace(compiled.emptyPasswordControl, '').replace(compiled.htmlClosingTag, '\n');
    if (test('passwordControlValue', safe) || test('credentialUse', probe) ||
        matches('translatedDeclaration', probe, supplied) ||
        matches('credentialSyntax', probe, rest => supplied(rest) && !test('prose', rest) && !test('status', rest)) ||
        matches('valueAsCredential', probe, (_, value) => !test('questionSubject', value.trim())) ||
        matches('parenthesizedValue', probe, (_, value) => !test('prose', value) && !test('directHelp', value))) return REDACTED;
    if (test('label', probe) || /authorization|cookie/i.test(probe)) {
      if (['assignment', 'qualifiedAssignment', 'standaloneDeclaration', 'explicitValue'].some(key => matches(key, probe, supplied)) ||
          ['declaration', 'qualifiedDeclaration'].some(key => matches(key, probe, rest => supplied(rest) && !test('status', rest))) ||
          ['replacement', 'qualifiedReplacement'].some(key => matches(key, probe, rest => supplied(rest) && !test('replacementHelp', rest))) ||
          matches('valueFirst', probe, (rest, subject) => !test('questionSubject', subject.trim()) && !test('valueFirstHelp', rest)) ||
          matches('direct', probe, rest => test('directValue', rest) && !test('prose', rest)) ||
          ['directVerb', 'transferVerb', 'paired'].some(key => matches(key, probe, rest =>
            supplied(rest) && !test('prose', rest) && !test('directHelp', rest)))) return REDACTED;
    }
    if (test('tokenHint', safe)) {
      if (matches('bearer', safe, rest => test('bearerValue', rest) && !test('bearerHelp', rest))) return REDACTED;
      for (const pattern of tokens) safe = safe.replace(pattern, REDACTED);
    }
    return safe;
  }

  const containsSecret = text => redactCredentialFields(text || '') !== (text || '');

  // Walk decoded values so JSON escapes and field order cannot hide a secret.
  function redactCredentialFields(value) {
    if (typeof value === 'string') {
      if (!/^\s*[\[{"]/.test(value)) return redactSecrets(value);
      let parsed;
      try { parsed = JSON.parse(value); } catch { return redactSecrets(value); }
      const safe = redactCredentialFields(parsed);
      return JSON.stringify(safe) === JSON.stringify(parsed) ? value : JSON.stringify(safe);
    }
    if (Array.isArray(value)) return value.map(redactCredentialFields);
    if (value && typeof value === 'object') {
      return Object.fromEntries(Object.entries(value)
        .filter(([key]) => redactSecrets(key) === key)
        .map(([key, field]) => [
          key, field != null && field !== '' && isCredentialField(key) ? REDACTED : redactCredentialFields(field),
        ]));
    }
    return value;
  }

  return { REDACTED, SECRET_NOTICE, redactSecrets, containsSecret, redactCredentialFields,
    isCredentialField, asksForCredential, questionRequestsCredential };
}
