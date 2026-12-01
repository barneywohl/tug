/**
 * What Tug tells the model about visuals when the engine is on.
 *
 * Written for small local models: one example in the exact shape, then one
 * short key list per type. The old rule's example is still valid input, so a
 * reply written to either rule draws.
 */

export const TUG_VISUAL_RULE_V2 = 'Visuals. Use one only when it makes the answer clearer than words, never to decorate. Use only numbers the person gave you or that you can state as fact; never make numbers up. Put the takeaway in words before the visual. A ```chart block holds one JSON object, for example {"type":"bar","title":"Cost by month","unit":"$","labels":["Jan","Feb","Mar"],"series":[{"name":"Cloud","data":[12,18,15]}]}. Types: bar (compare), line (change over time), area, pie or donut (parts of one whole, up to 6 parts), scatter ("series":[{"name":"Runs","data":[[1,2],[3,4]]}]), heatmap ("rows":[...],"columns":[...],"values":[[...]]), table ("columns":[...],"rows":[[...]]), kpi for a few key numbers ("metrics":[{"label":"Revenue","value":1200,"unit":"$","changePercent":12,"goodWhen":"up"}]), timeline ("events":[{"label":"Launch","start":"2026-03-01","end":"2026-03-14"}]), flow for steps ("nodes":[{"id":"a","label":"Ask"}],"edges":[{"from":"a","to":"b"}]), map of US states ("type":"map","data":{"CA":12,"TX":9}). Add "source" when you know where the numbers came from and "estimate":true when they are estimates. A process can also be a ```mermaid flowchart. Options side by side: a Markdown table. A formula: $$ on its own lines. At most two visuals in a reply.';

/** Asked once when a chart cannot be drawn. The model may only reshape what is there. */
export function repairPrompt(source: string, errors: string[]): string {
  return [
    'This ```chart block could not be drawn.',
    `Problem: ${errors.join(' ')}`,
    'Rewrite it as one valid JSON object in a ```chart block. Keep the same labels and numbers. Do not add, remove, round or guess any number. If the numbers are not there, reply with only the word NONE.',
    TUG_VISUAL_RULE_V2.replace(/^Visuals\. Use one only when it makes the answer clearer than words, never to decorate\. /, ''),
    'The block:',
    '```chart',
    source.slice(0, 6000),
    '```',
    'Reply with only the ```chart block.',
  ].join('\n');
}
