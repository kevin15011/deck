import React, { useId, useLayoutEffect, useRef, type ReactNode } from 'react';
import { NavigationIcon } from './navigation-icon';

type MobileDestination = 'chat' | 'terminals' | 'previews' | 'files' | 'team';
export type MobileView = MobileDestination | 'activity';

const labels: Record<MobileDestination, string> = {
 chat: 'Chat', terminals: 'Terminals', previews: 'Previews', files: 'Files', team: 'Team',
};
const icons: Record<MobileDestination, string> = {
 chat: 'M2 3h12v8H7l-3 3v-3H2ZM5 6h6M5 8h4',
 terminals: 'M1.5 2.5h13v11h-13ZM4 6l2 2-2 2m4 0h3',
 previews: 'M14 8a6 6 0 1 1-12 0 6 6 0 0 1 12 0ZM2 8h12M8 2c-3.5 3-3.5 9 0 12 3.5-3 3.5-9 0-12Z',
 files: 'M3.25 1.75h6l3.5 3.5v9h-9.5zM9.25 1.75v3.5h3.5M5.25 8h5M5.25 11h5',
 team: 'M8.5 5a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0ZM1 14c0-5 10-5 10 0M11 3c4 0 4 5 0 5M12 10c2 0 3 2 3 4',
};

type Counts = { terminals: number; previews: number; files?: number; team: number };
export function mobileDestinations(counts: Counts) {
 return (Object.keys(labels) as MobileDestination[]).map(view => ({
  view, label: labels[view], count: view === 'chat' ? undefined : counts[view] ?? '—',
 }));
}

const inspectorTabs = { files: 'review', team: 'subagents', activity: 'activity' } as const;
export function mobileInspectorTab(view: MobileView) {
 return view === 'files' || view === 'team' || view === 'activity' ? inspectorTabs[view] : undefined;
}

export function MobileNavigation({ view, onSelect, counts, terminalStatus, terminalBadges, hasProject }: {
 view: MobileView;
 onSelect: (view: MobileView) => void;
 counts: Counts;
 terminalStatus: string;
 terminalBadges: ReactNode;
 hasProject: boolean;
}) {
 return <nav className="mobile-workspace-nav" aria-label="Workspace">
  {mobileDestinations(counts).map(({ view: destination, label, count }) => <button
   key={destination}
   type="button"
   className="quiet"
   aria-current={view === destination ? 'page' : undefined}
   aria-label={[label, count, destination === 'terminals' ? terminalStatus : undefined].filter(value => value !== undefined && value !== '').join(' · ')}
   title={destination === 'terminals' ? terminalStatus : undefined}
   disabled={!hasProject && (destination === 'terminals' || destination === 'previews')}
   onClick={() => onSelect(destination)}
  >
   <span className="mobile-nav-icon"><svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round"><path d={icons[destination]} /></svg>
    {count !== undefined && <small>{count}</small>}
   </span>
   <span>{label}</span>
   {destination === 'terminals' && terminalBadges}
  </button>)}
 </nav>;
}

export function MobileSheet({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
 const dialog = useRef<HTMLDialogElement>(null);
 const closeButton = useRef<HTMLButtonElement>(null);
 const id = useId();
 useLayoutEffect(() => {
  const node = dialog.current!;
  node.showModal();
  closeButton.current?.focus({ preventScroll: true });
  return () => node.close();
 }, []);
 return <dialog
  ref={dialog}
  className="mobile-sheet"
  aria-labelledby={id}
  onCancel={event => {
   if (event.target !== event.currentTarget) return;
   event.preventDefault();
   onClose();
  }}
  onKeyDown={event => {
   if (event.key !== 'Tab' || !(event.target instanceof Element) ||
       event.target.closest('dialog[open]') !== event.currentTarget) return;
   const controls = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(
    'button, a[href], input, select, textarea, summary, [tabindex]',
   )).filter(control => control.tabIndex >= 0 && !control.matches(':disabled') &&
    !control.closest('[inert]') && control.getClientRects().length);
   const first = controls[0];
   const last = controls.at(-1);
   if (event.shiftKey && event.target === first || !event.shiftKey && event.target === last) {
    event.preventDefault();
    (event.shiftKey ? last : first)?.focus();
   }
  }}
  onClick={event => { if (event.target === event.currentTarget) onClose(); }}
 >
  <header>
   <h2 id={id}>{title}</h2>
   <button ref={closeButton} type="button" className="quiet" aria-label={`Close ${title}`} onClick={onClose}>
    <NavigationIcon kind="close" />
   </button>
  </header>
  <div className="mobile-sheet-body">{children}</div>
 </dialog>;
}
