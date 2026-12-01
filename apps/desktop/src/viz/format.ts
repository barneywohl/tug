/** Stable English formatting for exports; percentages are percentage points (24 -> 24%). */
export function formatNumber(value: number | null | undefined, units = '', compact = false): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return 'No data';
  const n = Object.is(value, -0) ? 0 : value;
  const abs = Math.abs(n);
  const currency: Record<string, string> = { USD: '$', EUR: '€', GBP: '£', JPY: '¥', '$': '$', '€': '€', '£': '£', '¥': '¥' };
  const symbol = Object.prototype.hasOwnProperty.call(currency, units) ? currency[units] : undefined;
  const suffix = compact ? abs >= 1e12 ? 'T' : abs >= 1e9 ? 'B' : abs >= 1e6 ? 'M' : abs >= 1e3 ? 'K' : '' : '';
  const divisor = ({ K: 1e3, M: 1e6, B: 1e9, T: 1e12 } as Record<string, number>)[suffix] ?? 1;
  const magnitude = abs / divisor;
  if (magnitude > 0 && magnitude < 1e-8) {
    const number = magnitude.toExponential(2).replace(/\.0+e/, 'e').replace(/(\.\d*?)0+e/, '$1e');
    return `${n < 0 ? '-' : ''}${symbol ?? ''}${number}${units === '%' ? '%' : units && !symbol ? ` ${units}` : ''}`;
  }
  const precision = suffix ? 1 : magnitude > 0 && magnitude < 0.01 ? Math.min(8, Math.ceil(-Math.log10(magnitude)) + 1) : 2;
  const number = magnitude.toLocaleString('en-US', { maximumFractionDigits: precision });
  return `${n < 0 ? '-' : ''}${symbol ?? ''}${number}${suffix}${units === '%' ? '%' : units && !symbol ? ` ${units}` : ''}`;
}
export function formatDate(date: string): string {
  return new Date(date).toLocaleDateString('en-US', { timeZone: 'UTC', month: 'short', day: 'numeric', year: 'numeric' });
}
/** All input, including attribute values, must pass through this at the SVG boundary. */
export function escapeXml(value: unknown): string {
  return String(value).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');
}
export function wrapText(value: string, chars: number): string[] {
  const result: string[] = [];
  let line = '';
  for (const word of value.split(/\s+/)) {
    let rest = word;
    if (line && line.length + rest.length + 1 > chars) { result.push(line); line = ''; }
    while (rest.length > chars) { result.push(rest.slice(0, chars)); rest = rest.slice(chars); }
    line = line ? `${line} ${rest}` : rest;
  }
  if (line) result.push(line);
  return result.length ? result : [''];
}
