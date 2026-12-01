/** Small 16px line icons for the visual toolbars. Stroke follows currentColor. */
const P = { width: 16, height: 16, viewBox: '0 0 16 16', fill: 'none', 'aria-hidden': true } as const;
const S = { stroke: 'currentColor', strokeWidth: 1.4, strokeLinecap: 'round', strokeLinejoin: 'round' } as const;

export type IconName = 'copy' | 'check' | 'wrap' | 'code' | 'diagram' | 'expand' | 'image' | 'file' | 'chart' | 'table' | 'plan' | 'math';

export function Icon({ name }: { name: IconName }) {
  switch (name) {
    case 'copy': return <svg {...P}><rect x="5.5" y="5.5" width="8" height="8" rx="1.8" {...S}/><path d="M10.5 3.2A1.7 1.7 0 0 0 9 2.5H4.2A1.7 1.7 0 0 0 2.5 4.2V9a1.7 1.7 0 0 0 .7 1.5" {...S}/></svg>;
    case 'check': return <svg {...P}><path d="m3.5 8.5 3 3 6-7" {...S} strokeWidth={1.6}/></svg>;
    case 'wrap': return <svg {...P}><path d="M2.5 4h11M2.5 8h9a2 2 0 0 1 0 4H8.5M2.5 12h3" {...S}/><path d="m9.8 10.6-1.4 1.4 1.4 1.4" {...S}/></svg>;
    case 'code': return <svg {...P}><path d="m5.5 4.5-3 3.5 3 3.5M10.5 4.5l3 3.5-3 3.5" {...S}/></svg>;
    case 'diagram': return <svg {...P}><rect x="2" y="2.5" width="5" height="3.5" rx="1" {...S}/><rect x="9" y="10" width="5" height="3.5" rx="1" {...S}/><path d="M4.5 6v2.5a1.5 1.5 0 0 0 1.5 1.5h3" {...S}/></svg>;
    case 'expand': return <svg {...P}><path d="M9.5 2.5h4v4M6.5 13.5h-4v-4M13.5 2.5 9 7M2.5 13.5 7 9" {...S}/></svg>;
    case 'image': return <svg {...P}><rect x="2.5" y="3" width="11" height="10" rx="1.8" {...S}/><circle cx="6" cy="6.5" r="1.1" {...S}/><path d="m3 12 3.5-3.5 2.5 2.5 1.5-1.5L13 12" {...S}/></svg>;
    case 'file': return <svg {...P}><path d="M4 1.75h5L12.25 5v9.25H4z" {...S}/><path d="M9 1.75V5h3.25" {...S}/></svg>;
    case 'chart': return <svg {...P}><path d="M2.5 2.5v11h11" {...S}/><path d="m4.5 10 3-3.5 2.5 2 3.5-4.5" {...S}/></svg>;
    case 'table': return <svg {...P}><rect x="2.5" y="3" width="11" height="10" rx="1.8" {...S}/><path d="M2.5 6.5h11M2.5 9.8h11M6.5 6.5V13" {...S}/></svg>;
    case 'plan': return <svg {...P}><circle cx="4" cy="4" r="1.5" {...S}/><circle cx="4" cy="12" r="1.5" {...S}/><path d="M4 5.5v5M7.5 4h6M7.5 12h6M7.5 8h4" {...S}/></svg>;
    case 'math': return <svg {...P}><path d="M3 4.5h4l-3 3.5 3 3.5H3M9.5 6.5l3.5 3.5M13 6.5 9.5 10" {...S}/></svg>;
  }
}

/** Icon-only toolbar button. The label is the accessible name and the hover tip. */
export function IconButton({ icon, label, onClick, pressed, done }: { icon: IconName; label: string; onClick: () => void; pressed?: boolean; done?: boolean }) {
  return <button type="button" className="tv-ico" aria-label={label} title={label} aria-pressed={pressed} data-done={done || undefined} onClick={onClick}>
    <span className="tv-ico-face"><Icon name={icon}/></span>
    <span className="tv-ico-face tv-ico-check"><Icon name="check"/></span>
  </button>;
}
