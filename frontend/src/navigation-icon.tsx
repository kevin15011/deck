import React from 'react';
// Original Deck1 presentational icon set; no transport dependencies.
export function NavigationIcon({ kind, expanded }: { kind: 'search' | 'collapse' | 'chevron' | 'panel' | 'pin' | 'plus' | 'refresh' | 'folder' | 'menu' | 'close' | 'more' | 'settings' | 'chat-layout' | 'both-layout' | 'workspace-layout'; expanded?: boolean }) {
    const paths = {
        search: 'M11 6.5a4.5 4.5 0 1 1-9 0 4.5 4.5 0 1 1 9 0ZM10 10l4 4',
        collapse: 'M4 2l4 4 4-4M4 14l4-4 4 4',
        pin: 'M6 2h6M7 2v4L4 9v1h8V9l-2-3V2M8 10v4', settings: 'M6.5 1.5h3l.4 1.6 1.4.8 1.6-.4 1.5 2.6-1.2 1.2v1.4l1.2 1.2-1.5 2.6-1.6-.4-1.4.8-.4 1.6h-3l-.4-1.6-1.4-.8-1.6.4-1.5-2.6 1.2-1.2V7.3L1.6 6.1l1.5-2.6 1.6.4 1.4-.8Z', 'chat-layout': 'M2 3h12v10H2ZM3.5 5h6m-6 2.5h8m-8 2.5h5', 'both-layout': 'M2 3h12v10H2ZM8 3v10M3.5 5h3m-3 2.5h3m3-2.5h3m-3 2.5h3', 'workspace-layout': 'M2 3h12v10H2ZM2 6h12M6 6v7', chevron: 'm6 4 4 4-4 4', panel: 'M2.5 3h11v10h-11ZM9.5 3v10', plus: 'M8 3v10M3 8h10', refresh: 'M13 6a5 5 0 1 0 .2 4M13 2v4H9', folder: 'M2 4h5l1.5 2H14v7H2Z', menu: 'M3 4h10M3 8h10M3 12h10', close: 'm4 4 8 8m0-8-8 8' };
    return <svg className="navigation-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">{kind === 'more' ? <><circle cx="3" cy="8" r=".7"/><circle cx="8" cy="8" r=".7"/><circle cx="13" cy="8" r=".7"/></> : <><path d={paths[kind]} transform={kind === 'chevron' && expanded ? 'rotate(90 8 8)' : undefined}/>{kind === 'settings' && <circle cx="8" cy="8" r="2"/>}</>}</svg>;
}
