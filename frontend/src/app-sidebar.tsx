import { otherSessionAttention } from './sidebar-state';
import { Sidebar, SidebarOpener, useSidebarAttention, type Navigation } from './sidebar';
import { SidebarAttention } from './sidebar-attention';
import { useOriginalHistory } from './history';
import { NavigationIcon } from './navigation-icon';
import type { Preview } from './images';
import React from 'react';
import { sidebarPanelId, useSidebarPanel, useSidebarHover } from './drawer-motion';
import type { Workspace } from './api';
import { DeckBrand } from './deck-logo';

function outsidePanel(event: React.MouseEvent<HTMLDialogElement>) {
 const bounds = event.currentTarget.getBoundingClientRect();

 return (
  event.clientX < bounds.left ||
  event.clientX > bounds.right ||
  event.clientY < bounds.top ||
  event.clientY > bounds.bottom
 );
}

type UseAppSidebarOptions = {
 sidebarMeta: Navigation;
 w: Workspace | undefined;
 connected: boolean;
 openingSession: { id: string; name: string; error?: string } | undefined;
 notificationsOpen: boolean;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 preview: Preview | undefined;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 globalTerminals: boolean;
 settingsOpen: boolean;
 nav: boolean;
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
 drawer: React.RefObject<HTMLDialogElement | null>;
 selectLiveSession: (id: string) => void;
 narrow: boolean;
 sidebarDocked: boolean;
 inspectorOpen: boolean;
 selectHistory: (value: { project: string; session: string }, leadRunner?: string) => Promise<void>;
};

export function useAppSidebar({
 sidebarMeta,
 w,
 connected,
 openingSession,
 notificationsOpen,
 original,
 selected,
 preview,
 sessionDialog,
 globalTerminals,
 settingsOpen,
 nav,
 setNav,
 drawer,
 selectLiveSession,
 narrow,
 sidebarDocked,
 inspectorOpen,
 selectHistory,
}: UseAppSidebarOptions) {
 const attention = useSidebarAttention(w, original, sidebarMeta);
 const viewedSession = original.selection?.session ?? openingSession?.id ?? selected;
 const attentionBlocked =
  globalTerminals || settingsOpen || !!sessionDialog || !!preview || notificationsOpen || !!openingSession;
 // The desktop inspector is modeless. The narrow inspector contains keyboard focus.
 const hoverSidebar = useSidebarHover(
  drawer,
  !sidebarDocked && !nav && !attentionBlocked && !(narrow && inspectorOpen),
 );
 const sidebarHidden = !sidebarDocked && !nav && !hoverSidebar.open;
 useSidebarPanel(drawer, sidebarDocked, nav && !sidebarDocked, hoverSidebar.open);
 const openLiveFromSidebar = (id: string) => {
  hoverSidebar.close();
  selectLiveSession(id);
 };
 const openHistoryFromSidebar = (value: { project: string; session: string }) => {
  hoverSidebar.close();
  void selectHistory(value);
 };
 const otherAttention = otherSessionAttention(attention, viewedSession);
 const opener = !sidebarDocked && (
  <SidebarOpener count={otherAttention.length} open={nav || hoverSidebar.open} onOpen={() => setNav(true)} />
 );
 const attentionBubbles = sidebarHidden && !attentionBlocked && (
  <SidebarAttention
   rows={otherAttention}
   connected={connected}
   onNavigate={(row) =>
    row.history ? openHistoryFromSidebar({ project: row.project, session: row.id }) : openLiveFromSidebar(row.id)
   }
  />
 );
 return {
  attention,
  hoverSidebar,
  sidebarHidden,
  openLiveFromSidebar,
  openHistoryFromSidebar,
  opener,
  attentionBubbles,
 };
}

type SettingsButtonProps = {
 settingsOpen: boolean;
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
};

export function SettingsButton({ settingsOpen, setSettingsOpen, setNav }: SettingsButtonProps) {
 return (
  <div className="deck-menu">
   <button
    type="button"
    className="quiet deck-menu-toggle"
    aria-label="Settings"
    aria-pressed={settingsOpen}
    onClick={() => {
     setNav(false);
     setSettingsOpen(true);
    }}
   >
    <NavigationIcon kind="settings" />
    <span>Settings</span>
   </button>
  </div>
 );
}

type SessionSidebarProps = {
 sidebarMeta: Navigation;
 setSidebarMeta: React.Dispatch<React.SetStateAction<Navigation>>;
 w: Workspace | undefined;
 connected: boolean;
 busy: boolean;
 openingSession: { id: string; name: string; error?: string } | undefined;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 globalTerminals: boolean;
 terminalCount: number;
 setGlobalTerminals: React.Dispatch<React.SetStateAction<boolean>>;
 nav: boolean;
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
 drawer: React.RefObject<HTMLDialogElement | null>;
 backdropPressed: React.RefObject<boolean>;
 narrow: boolean;
 sidebarDocked: boolean;
 toggleSidebarPin: () => void;
 sidebarChanged: () => Promise<void>;
 createConversation: (projectId?: string | undefined) => Promise<void>;
 settingsButton: React.ReactNode;
 attention: {
  id: string;
  project: string;
  projectName: string;
  title: string;
  history: boolean;
  count: number;
  permissions: import('./api').Decision[];
  storageScope: string;
 }[];
 hoverSidebar: ReturnType<typeof useSidebarHover>;
 sidebarHidden: boolean;
 openLiveFromSidebar: (id: string) => void;
 openHistoryFromSidebar: (value: { project: string; session: string }) => void;
};

export function SessionSidebar({
 sidebarMeta,
 setSidebarMeta,
 w,
 connected,
 busy,
 openingSession,
 original,
 selected,
 globalTerminals,
 terminalCount,
 setGlobalTerminals,
 nav,
 setNav,
 drawer,
 backdropPressed,
 narrow,
 sidebarDocked,
 toggleSidebarPin,
 sidebarChanged,
 createConversation,
 settingsButton,
 attention,
 hoverSidebar,
 sidebarHidden,
 openLiveFromSidebar,
 openHistoryFromSidebar,
}: SessionSidebarProps) {
 return (
  <dialog
   ref={drawer}
   id={sidebarPanelId}
   className={sidebarDocked ? 'sidebar' : 'session-drawer'}
   role={sidebarDocked ? 'navigation' : undefined}
   aria-label="Projects and sessions"
   inert={sidebarHidden}
   onCancel={(e) => {
    if (e.target === e.currentTarget) {
     e.preventDefault();
     setNav(false);
    }
   }}
   onPointerDown={(e) => {
    backdropPressed.current = e.target === e.currentTarget && outsidePanel(e);
   }}
   onClick={(e) => {
    if (nav && backdropPressed.current && e.target === e.currentTarget && outsidePanel(e)) setNav(false);
    backdropPressed.current = false;
   }}
  >
   <div className="sidebar-brand">
    <DeckBrand />
    <div className="sidebar-controls">
     {!narrow && (
      <button
       type="button"
       className="quiet sidebar-pin"
       aria-label={sidebarDocked ? 'Unpin sidebar' : 'Pin sidebar'}
       title={sidebarDocked ? 'Unpin sidebar' : 'Pin sidebar'}
       onClick={toggleSidebarPin}
      >
       <NavigationIcon kind="pin" />
      </button>
     )}
     {!sidebarDocked && (
      <button
       type="button"
       className="quiet sidebar-close"
       aria-label="Close project navigation"
       title="Close project navigation"
       onClick={() => {
        hoverSidebar.close();
        setNav(false);
       }}
      >
       <NavigationIcon kind="close" />
      </button>
     )}
    </div>
   </div>
   <Sidebar
    terminalsSelected={globalTerminals}
    terminalCount={terminalCount}
    onTerminals={() => {
     hoverSidebar.close();
     setNav(false);
     setGlobalTerminals(true);
    }}
    meta={sidebarMeta}
    setMeta={setSidebarMeta}
    w={w}
    history={original}
    selected={globalTerminals ? '' : (openingSession?.id ?? selected)}
    connected={connected}
    busy={busy}
    collapsed={sidebarHidden}
    attention={attention}
    onSelect={openLiveFromSidebar}
    onHistory={openHistoryFromSidebar}
    onNew={(id) => void createConversation(id)}
    onChanged={sidebarChanged}
   />
   {settingsButton}
  </dialog>
 );
}
