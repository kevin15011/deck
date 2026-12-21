import React, { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { createPortal } from 'react-dom';
import type { Workspace } from './api';
import { useAppLayout, useSidebarLayout } from './app-layout';
import { MobileNavigation, mobileInspectorTab, type MobileView } from './app-mobile';
import { TerminalBadges, type projectTerminalSummary } from './app-terminal';
import { BrowserDeviceOffer } from './browser-device';
import { OriginalConversation, type HistorySelection, type useOriginalHistory } from './history';
import { PaneDivider } from './pane-divider';
import { PreviewControl } from './previews';
import { SecondaryInfoProvider } from './secondary-info';
import { SessionLoading } from './session-loading';
import { readPreference, resolveTerminalPosition, type ChatWidth, type TerminalPosition } from './preferences';
import { storedFlag, useLayoutPreference } from './session-layout';

type OpeningSession = { id: string; name: string; error?: string };

export function useWorkspaceScreen({ scope, hasProject, originalSelection, openingSession, sessionDialog }: {
 scope: string;
 hasProject: boolean;
 originalSelection: HistorySelection | undefined;
 sessionDialog: string | null;
 openingSession: OpeningSession | undefined;
}) {
 const layout = useAppLayout(scope);
 const { narrow, sidebarDocked, toggleSidebarPin } = useSidebarLayout(layout);
 const [globalTerminals, setGlobalTerminals] = useState(
  () => new URL(location.href).searchParams.get('terminals') === '1',
 );
 const [terminalPosition, setTerminalPosition] = useLayoutPreference(scope, 'terminal-position',
  value => resolveTerminalPosition(value || readPreference('terminal-position')));
 const [terminalDock, setTerminalDock] = useLayoutPreference(scope, 'terminal-open', storedFlag);
 const [inspectorOpen, setDesktopInspectorOpen] = useLayoutPreference(scope, 'inspector-open', storedFlag);
 const [terminalFront, setTerminalFront] = useLayoutPreference(scope, 'terminal-front', storedFlag);
 const [mobileChoice, setMobileChoice] = useLayoutPreference<MobileView>(scope, 'mobile-view', value =>
  value === 'terminals' || value === 'previews' || value === 'files' || value === 'team' || value === 'activity'
   ? value : 'chat');
 const wasNarrow = useRef(narrow);

 // The right-hand terminal overlays the session's last inspector tab. Moving
 // it away restores that tab and its visibility without sharing mutable refs.
 const rightActive = terminalFront && terminalPosition === 'right' && terminalDock && hasProject;
 const tab = rightActive ? 'terminal' : layout.tab;
 const desktopInspectorOpen = rightActive || inspectorOpen;
 const mobileView = (mobileChoice === 'terminals' && (!terminalDock || !hasProject))
  || (mobileChoice === 'previews' && !hasProject) ? 'chat' : mobileChoice;
 const inspectorTab = mobileInspectorTab(mobileView);
 const mobile = narrow ? { view: mobileView, select: selectMobileView } : undefined;
 const activeTab = mobile ? inspectorTab ?? (mobileView === 'chat' ? 'conversation' : mobileView) : tab;
 const sessionBodyVisible = !globalTerminals && (!originalSelection || !!openingSession);
 const { contentMode, setContentMode, setSettingsOpen, nav, settingsOpen } = layout;

 function setTab(value: string) {
  setTerminalFront(value === 'terminal');
  if (value === 'terminal') setTerminalDock(true);
  else {
   layout.setTab(value);
   if (rightActive) setDesktopInspectorOpen(true);
  }
 }

 useEffect(() => {
  const becameDesktop = wasNarrow.current && !narrow;
  wasNarrow.current = narrow;
  if (becameDesktop && terminalPosition === 'right' && mobileView === 'terminals') setTerminalFront(true);
 }, [narrow, terminalPosition, mobileView, setTerminalFront]);

 const revealComposer = useCallback(() => {
  if (narrow) setMobileChoice('chat');
  else if (contentMode === 'workspace') setContentMode('both');
 }, [narrow, contentMode, setMobileChoice, setContentMode]);

 function selectMobileView(view: MobileView) {
  setMobileChoice(view);
  if (view === 'terminals') setTerminalDock(true);
 }

 function openProjectTerminal() {
  if (mobile) {
   mobile.select('terminals');
   return;
  }
  setTerminalDock(true);
  if (terminalPosition === 'right') setTerminalFront(true);
 }

 function changeTerminalPosition(next: TerminalPosition) {
  if (next === terminalPosition) return;
  setTerminalPosition(next);
  setTerminalFront(next === 'right' && terminalDock);
 }

 function returnToMobileChat() {
  mobile?.select('chat');
 }

 return {
  ...layout, tab, setTab, narrow, sidebarDocked, toggleSidebarPin, globalTerminals, setGlobalTerminals,
  sessionBodyVisible, showTerminalDock: terminalDock && sessionBodyVisible,
  showLiveAttention: !originalSelection, overlaysClosed: !settingsOpen && !nav && !sessionDialog,
  openPreviewSettings: () => setSettingsOpen(true),
  mobileTerminal: mobile && { active: mobileView === 'terminals' },
  terminalPosition, changeTerminalPosition,
  terminalDock, setTerminalDock, desktopInspectorOpen, setDesktopInspectorOpen,
  mobile, activeTab, chatPaneVisible: !mobile || mobileView === 'chat',
  mobileInspectorOpen: mobile ? !!inspectorTab : undefined,
  openProjectTerminal, returnToMobileChat, revealComposer,
  mobileHeader: mobile && {
   switchSession: () => layout.setNav(true),
   openActivity: () => selectMobileView('activity'),
  },
 };
}

export function WorkspaceFrame({ root, chatWidth, terminalPosition, sidebarDocked, globalTerminals, scope, blocked, sidebar, hostTerminals, originalHistory, children }: {
 root: RefObject<HTMLDivElement | null>;
 chatWidth: ChatWidth;
 terminalPosition: TerminalPosition;
 sidebarDocked: boolean;
 globalTerminals: boolean;
 scope: string;
 blocked: boolean;
 sidebar: ReactNode;
 hostTerminals: ReactNode;
 originalHistory: ReactNode;
 children: ReactNode;
}) {
 const skip = globalTerminals ? { target: '#host-terminals', label: 'terminals' } : { target: '#conversation', label: 'conversation' };
 return <SecondaryInfoProvider scopeKey={scope} blocked={blocked}>
  <div ref={root} data-chat-width={chatWidth} data-terminal-position={terminalPosition} data-sidebar-docked={sidebarDocked ? 'true' : undefined} className="workbench">
   <a className="skip" href={skip.target}>Skip to {skip.label}</a>
   {sidebar}
   {globalTerminals ? hostTerminals : originalHistory}
   {children}
  </div>
 </SecondaryInfoProvider>;
}

export function HistoryScreen({ original, continuationIssue, nav, opener, attentionBubbles }: {
 original: ReturnType<typeof useOriginalHistory>;
 continuationIssue: string;
 nav: boolean;
 opener: ReactNode;
 attentionBubbles: ReactNode;
}) {
 const { selection, pages } = original;
 if (!selection) return null;
 const name = pages[selection.project]?.sessions.find(session => session.sessionId === selection.session)?.title;
 return <OriginalConversation key={selection.session} name={name} selection={selection} continuationIssue={continuationIssue}
  navigationOpen={nav} navigationOpener={opener} attentionBubbles={attentionBubbles}/>;
}

type SessionScreenProps = {
 mobile: ReturnType<typeof useWorkspaceScreen>['mobile'];
 activeTab: string;
 visible: boolean;
 openingSession: OpeningSession | undefined;
 loadingHistory: boolean;
 split: number;
 content: RefObject<HTMLDivElement | null>;
 onRetry: (id: string) => void;
 header: ReactNode;
 attention: ReactNode;
 showLiveAttention: boolean;
 offerRemember: boolean;
 workspace: Pick<Workspace, 'preview_revision'> | undefined;
 availability: ReactNode;
 notice: ReactNode;
 conversation: ReactNode;
 inspector: ReactNode;
 terminalDock: ReactNode;
 terminalPosition: TerminalPosition;
 terminalOpen: boolean;
 terminalHeight: number;
 setTerminalHeight: (value: number) => void;
 terminalWidth: number;
 setTerminalWidth: (value: number) => void;
 rightTerminalSlot: HTMLElement | null;
 project: Workspace['sessions'][number]['project'];
 connected: boolean;
 openPreviewSettings: () => void;
 terminals: ReturnType<typeof projectTerminalSummary>;
 changedFiles: number | undefined;
 activeSubagents: number;
};

export function SessionScreen({
 mobile, activeTab, visible, openingSession, loadingHistory, split, content, onRetry, header, attention,
 showLiveAttention, offerRemember, workspace, availability, notice, conversation, inspector, terminalDock,
 terminalPosition, terminalOpen, terminalHeight, setTerminalHeight, terminalWidth, setTerminalWidth,
 rightTerminalSlot, project, connected, openPreviewSettings, terminals, changedFiles, activeSubagents,
}: SessionScreenProps) {
 const [previewCount, setPreviewCount] = useState<{ projectId: string; count: number }>();
 const [bottomSlot, setBottomSlot] = useState<HTMLDivElement | null>(null);
 const [leftSlot, setLeftSlot] = useState<HTMLElement | null>(null);
 // Keep one persistent portal host so moving between bottom, right, and left never remounts TerminalView.
 const [terminalHost] = useState<HTMLDivElement | null>(() => {
  if (typeof document === 'undefined') return null;
  const host = document.createElement('div');
  host.className = 'terminal-dock-host';
  return host;
 });
 const placement = mobile ? 'mobile' : terminalPosition;
 const showLeft = placement === 'left' && terminalOpen;
 const showBottom = (placement === 'bottom' || placement === 'mobile') && terminalOpen;

 useLayoutEffect(() => {
  if (!terminalHost) return;
  const target = placement === 'right' ? rightTerminalSlot : placement === 'left' ? leftSlot : bottomSlot;
  if (!target) {
   terminalHost.remove();
   return;
  }
  if (terminalHost.parentElement !== target) {
   const active = document.activeElement;
   const restoreFocus = active instanceof HTMLElement && terminalHost.contains(active) ? active : null;
   target.appendChild(terminalHost);
   if (restoreFocus?.isConnected) restoreFocus.focus({ preventScroll: true });
  }
 }, [terminalHost, placement, rightTerminalSlot, leftSlot, bottomSlot]);

 useEffect(() => () => {
  terminalHost?.remove();
 }, [terminalHost]);

 return <div hidden={!visible} data-live-session-opening={openingSession ? true : undefined} data-mobile-workspace={mobile && ''}
  className={'app-body' + (loadingHistory ? ' session-opening' : '') + ' content-both'}
  style={{ '--pane-split': split + '%' } as React.CSSProperties}>
  {header}
  {showLiveAttention && attention}
  {offerRemember && workspace && <BrowserDeviceOffer connected={connected}/>}
  {availability}
  <div className="session-panes" data-mobile-view={mobile?.view} data-terminal-position={mobile ? undefined : terminalPosition}>
   {notice}
   {showLeft && <>
    <aside ref={setLeftSlot} id="session-terminal-left" className="terminal-side-panel" aria-label="Project terminals"
     style={{ width: terminalWidth + '%' }}/>
    <PaneDivider variant="terminal-left" hidden={false} value={terminalWidth} onChange={setTerminalWidth}/>
   </>}
   <div ref={content} inert={!!openingSession} className={'panes slice-panes ' + (activeTab !== 'conversation' ? 'activity-selected' : '')}>
    {conversation}
    {inspector}
    {mobile && project && <PreviewControl key={project.id} projectId={project.id} connected={connected}
     previewRevision={workspace?.preview_revision} onOpenSettings={openPreviewSettings} embedded={{ active: mobile.view === 'previews' }}
     onCount={setPreviewCount}/>}
   </div>
   {showBottom && <>
    {!mobile && <PaneDivider variant="terminal-bottom" hidden={false} value={terminalHeight} onChange={setTerminalHeight}/>}
    <div ref={setBottomSlot} className="terminal-dock" hidden={!!mobile && mobile.view !== 'terminals'}
     style={mobile ? undefined : { height: terminalHeight + '%' }}/>
   </>}
   {terminalHost ? createPortal(terminalDock, terminalHost) : null}
   {openingSession && <SessionLoading name={openingSession.name} error={openingSession.error} onRetry={() => onRetry(openingSession.id)}/>}
  </div>
  {mobile && <MobileNavigation view={mobile.view} onSelect={mobile.select} hasProject={!!project}
   counts={{
    terminals: terminals.terminalCount,
    previews: previewCount && previewCount.projectId === project?.id ? previewCount.count : 0,
    files: changedFiles,
    team: activeSubagents,
   }}
   terminalStatus={terminals.projectTerminalStatus}
   terminalBadges={<TerminalBadges statuses={terminals.projectTerminalStatuses}/>}/>}
 </div>;
}

export function SessionAvailabilityNotice({ message, replacementProject, connected, busy, onCreate }: {
 message: string | undefined | null;
 replacementProject: Workspace['sessions'][number]['project'];
 connected: boolean;
 busy: boolean;
 onCreate: (projectId: string) => Promise<void>;
}) {
 if (!message) return null;
 return <div className="error app-error" role="alert">
  {message}
  {replacementProject && <button type="button" className="quiet" disabled={!connected || busy} onClick={() => void onCreate(replacementProject.id)}>
   Start a session in the current folder
  </button>}
 </div>;
}
