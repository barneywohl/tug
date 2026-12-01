/**
 * Map lite: the 50 US states plus DC as an equal-area tile grid (the layout
 * newsrooms use). No geodata, no network, every state the same size so small
 * states are not lost. [code, name, column, row].
 */
export const US_TILES: readonly [string, string, number, number][] = [
  ['AK', 'Alaska', 0, 0], ['ME', 'Maine', 10, 0],
  ['VT', 'Vermont', 9, 1], ['NH', 'New Hampshire', 10, 1],
  ['WA', 'Washington', 0, 2], ['ID', 'Idaho', 1, 2], ['MT', 'Montana', 2, 2], ['ND', 'North Dakota', 3, 2], ['MN', 'Minnesota', 4, 2],
  ['IL', 'Illinois', 5, 2], ['WI', 'Wisconsin', 6, 2], ['MI', 'Michigan', 7, 2], ['NY', 'New York', 8, 2], ['RI', 'Rhode Island', 9, 2], ['MA', 'Massachusetts', 10, 2],
  ['OR', 'Oregon', 0, 3], ['NV', 'Nevada', 1, 3], ['WY', 'Wyoming', 2, 3], ['SD', 'South Dakota', 3, 3], ['IA', 'Iowa', 4, 3],
  ['IN', 'Indiana', 5, 3], ['OH', 'Ohio', 6, 3], ['PA', 'Pennsylvania', 7, 3], ['NJ', 'New Jersey', 8, 3], ['CT', 'Connecticut', 9, 3],
  ['CA', 'California', 0, 4], ['UT', 'Utah', 1, 4], ['CO', 'Colorado', 2, 4], ['NE', 'Nebraska', 3, 4], ['MO', 'Missouri', 4, 4],
  ['KY', 'Kentucky', 5, 4], ['WV', 'West Virginia', 6, 4], ['VA', 'Virginia', 7, 4], ['MD', 'Maryland', 8, 4], ['DE', 'Delaware', 9, 4],
  ['AZ', 'Arizona', 1, 5], ['NM', 'New Mexico', 2, 5], ['KS', 'Kansas', 3, 5], ['AR', 'Arkansas', 4, 5], ['TN', 'Tennessee', 5, 5],
  ['NC', 'North Carolina', 6, 5], ['SC', 'South Carolina', 7, 5], ['DC', 'District of Columbia', 8, 5],
  ['OK', 'Oklahoma', 3, 6], ['LA', 'Louisiana', 4, 6], ['MS', 'Mississippi', 5, 6], ['AL', 'Alabama', 6, 6], ['GA', 'Georgia', 7, 6],
  ['HI', 'Hawaii', 0, 7], ['TX', 'Texas', 3, 7], ['FL', 'Florida', 8, 7],
];

const BY_KEY = new Map<string, readonly [string, string, number, number]>();
for (const t of US_TILES) { BY_KEY.set(t[0].toLowerCase(), t); BY_KEY.set(t[1].toLowerCase(), t); }
BY_KEY.set('washington dc', BY_KEY.get('dc')!); BY_KEY.set('washington, d.c.', BY_KEY.get('dc')!); BY_KEY.set('d.c.', BY_KEY.get('dc')!);

/** "CA", "ca", "California" -> the tile; anything else -> undefined. */
export function usState(key: string): { code: string; name: string } | undefined {
  const t = BY_KEY.get(key.trim().toLowerCase().replace(/\s+/g, ' ').replace(/^state of /, ''));
  return t ? { code: t[0], name: t[1] } : undefined;
}
