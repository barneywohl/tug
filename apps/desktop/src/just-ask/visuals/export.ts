/**
 * Copy image / Copy SVG for visuals. Works offline: the SVG is made
 * standalone (computed colors and fonts inlined), then drawn to a canvas for PNG.
 */

const PROPS = ['fill', 'fill-opacity', 'stroke', 'stroke-width', 'stroke-opacity', 'stroke-dasharray', 'stroke-linecap', 'stroke-linejoin', 'opacity', 'font-family', 'font-size', 'font-weight', 'font-variant-numeric', 'letter-spacing', 'text-anchor', 'dominant-baseline'];

/** A copy of an on-screen SVG that looks the same with no stylesheet around it. */
export function standaloneSvg(svg: SVGSVGElement, background?: string): string {
  const clone = svg.cloneNode(true) as SVGSVGElement;
  const live = [svg, ...Array.from(svg.querySelectorAll('*'))];
  const copy = [clone, ...Array.from(clone.querySelectorAll('*'))];
  live.forEach((el, i) => {
    const target = copy[i] as SVGElement;
    if (!target || typeof getComputedStyle !== 'function') return;
    const cs = getComputedStyle(el);
    const style = PROPS.map(p => { const v = cs.getPropertyValue(p); return v ? `${p}:${v}` : ''; }).filter(Boolean).join(';');
    if (style) target.setAttribute('style', `${target.getAttribute('style') ?? ''};${style}`);
    target.removeAttribute('class');
  });
  // Hit areas are for the pointer only.
  clone.querySelectorAll('[data-tv-hit],.tv-hit').forEach(n => n.remove());
  clone.setAttribute('xmlns', 'http://www.w3.org/2000/svg');
  const w = svg.viewBox.baseVal?.width || svg.getBoundingClientRect().width;
  const h = svg.viewBox.baseVal?.height || svg.getBoundingClientRect().height;
  if (w && h) { clone.setAttribute('width', String(w)); clone.setAttribute('height', String(h)); }
  if (background) {
    const rect = document.createElementNS('http://www.w3.org/2000/svg', 'rect');
    rect.setAttribute('x', String(svg.viewBox.baseVal?.x ?? 0)); rect.setAttribute('y', String(svg.viewBox.baseVal?.y ?? 0));
    rect.setAttribute('width', '100%'); rect.setAttribute('height', '100%'); rect.setAttribute('fill', background);
    clone.insertBefore(rect, clone.firstChild);
  }
  return new XMLSerializer().serializeToString(clone);
}

export const svgDataUrl = (svg: string) => `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;

/** Rasterize SVG text at 2x. Only data: URLs are used, so the app CSP allows it. */
export async function svgToPng(svg: string, width: number, height: number, scale = 2): Promise<Blob> {
  const img = new Image();
  img.decoding = 'async';
  await new Promise<void>((resolve, reject) => { img.onload = () => resolve(); img.onerror = () => reject(new Error('image')); img.src = svgDataUrl(svg); });
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('canvas');
  ctx.scale(scale, scale);
  ctx.drawImage(img, 0, 0, width, height);
  return await new Promise<Blob>((resolve, reject) => canvas.toBlob(b => b ? resolve(b) : reject(new Error('png')), 'image/png'));
}

/** Put a PNG on the clipboard. Falls back to the SVG text where images cannot be copied. */
export async function copyImage(svg: string, width: number, height: number): Promise<'image' | 'svg'> {
  const Item = (globalThis as { ClipboardItem?: typeof ClipboardItem }).ClipboardItem;
  if (Item && navigator.clipboard?.write) {
    try {
      // Safari wants the promise inside the item so the copy stays inside the click.
      await navigator.clipboard.write([new Item({ 'image/png': svgToPng(svg, width, height) })]);
      return 'image';
    } catch { /* fall through to text */ }
  }
  if (!navigator.clipboard?.writeText) throw new Error('clipboard');
  await navigator.clipboard.writeText(svg);
  return 'svg';
}

export async function copyText(text: string): Promise<void> {
  if (!navigator.clipboard?.writeText) throw new Error('clipboard');
  await navigator.clipboard.writeText(text);
}
