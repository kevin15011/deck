import React, { useCallback, useState, type ReactNode, type RefObject } from 'react';
import type { Workspace } from './api';
import { useAppLayout, useSidebarLayout } from './app-layout';
import { MobileNavigation, mobileInspectorTab, type MobileView } from './app-mobile';
import { TerminalBadges, type projectTerminalSummary } from './app-terminal';
import { BrowserDeviceOffer } from './browser-device';
import { OriginalConversation, type HistorySelection, type useOriginalHistory } from './history';
import { PreviewControl } from './previews';
import { SecondaryInfoProvider } from './secondary-info';
import { SessionLoading } from './session-loading';
import type { ChatWidth } from './preferences';

type OpeningSession = { id: string; name: string; error?: string };

export function useWorkspaceScreen({ selected, originalSelection, openingSession, sessionDialog }: {
 selected: string;
 originalSelection: HistorySelection | undefined;
 sessionDialog: string | null;
 openingSession: OpeningSession | undefined;
}) {
 const layout = useAppLayout();
 const { narrow, sidebarDocked, toggleSidebarPin } = useSidebarLayout(layout);
 const [globalTerminals, setGlobalTerminals] = useState(
  () => new URL(location.href).searchParams.get('terminals') === '1',
 );
 const [terminalDock, setTerminalDock] = useState(false);
 const [mobileChoice, setMobileChoice] = useState<{ session: string; view: MobileView }>();

 const mobileView = mobileChoice?.session === selected ? mobileChoice.view : 'chat';
 const inspectorTab = mobileInspectorTab(mobileView);
 const mobile = narrow ? { view: mobileView, select: selectMobileView } : undefined;
 const activeTab = mobile ? inspectorTab ?? (mobileView === 'chat' ? 'conversation' : mobileView) : layout.tab;
 const sessionBodyVisible = !globalTerminals && (!originalSelection || !!openingSession);
 const { contentMode, setContentMode, setTab, setSettingsOpen, nav, settingsOpen } = layout;
 // Preserve the desktop tab when returning from a narrow screen unless the action reveals the composer.
 const revealComposer = useCallback(() => {
  if (narrow) setTab('conversation');
  else if (contentMode === 'workspace') setContentMode('both');
 }, [narrow, contentMode, setTab, setContentMode]);

 function selectMobileView(view: MobileView) {
  setMobileChoice({ session: selected, view });
  if (view === 'terminals') setTerminalDock(true);
 }

 function openProjectTerminal() {
  if (mobile) mobile.select('terminals');
  else setTerminalDock(true);
 }

 function returnToMobileChat() {
  mobile?.select('chat');
 }

 return {
  ...layout, narrow, sidebarDocked, toggleSidebarPin, globalTerminals, setGlobalTerminals,
  sessionBodyVisible, showTerminalDock: terminalDock && sessionBodyVisible,
  showLiveAttention: !originalSelection, overlaysClosed: !settingsOpen && !nav && !sessionDialog,
  openPreviewSettings: () => setSettingsOpen(true),
  mobileTerminal: mobile && { active: mobileView === 'terminals' },
  terminalDock, setTerminalDock, mobile, activeTab, chatPaneVisible: !mobile || mobileView === 'chat',
  mobileInspectorOpen: mobile && !!inspectorTab, openProjectTerminal, returnToMobileChat, revealComposer,
  mobileHeader: mobile && {
   switchSession: () => layout.setNav(true),
   openActivity: () => selectMobileView('activity'),
  },
 };
}

export function WorkspaceFrame({ root, chatWidth, sidebarDocked, globalTerminals, scope, blocked, sidebar, hostTerminals, originalHistory, children }: {
 root: RefObject<HTMLDivElement | null>;
 chatWidth: ChatWidth;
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
  <div ref={root} data-chat-width={chatWidth} data-sidebar-docked={sidebarDocked ? 'true' : undefined} className="workbench">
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
 project: Workspace['sessions'][number]['project'];
 connected: boolean;
 openPreviewSettings: () => void;
 terminals: ReturnType<typeof projectTerminalSummary>;
 changedFiles: number | undefined;
 activeSubagents: number;
};

export function SessionScreen({
 mobile, activeTab, visible, openingSession, loadingHistory, split, content, onRetry, header, attention,
 showLiveAttention, offerRemember, workspace, availability, notice, conversation, inspector, terminalDock, project,
 connected, openPreviewSettings, terminals, changedFiles, activeSubagents,
}: SessionScreenProps) {
 const [previewCount, setPreviewCount] = useState<{ projectId: string; count: number }>();
 return <div hidden={!visible} data-live-session-opening={openingSession ? true : undefined} data-mobile-workspace={mobile && ''}
  className={'app-body' + (loadingHistory ? ' session-opening' : '') + ' content-both'}
  style={{ '--pane-split': split + '%' } as React.CSSProperties}>
  {header}
  {showLiveAttention && attention}
  {offerRemember && workspace && <BrowserDeviceOffer connected={connected}/>}
  {availability}
  <div className="session-panes" data-mobile-view={mobile?.view}>
   {notice}
   <div ref={content} inert={!!openingSession} className={'panes slice-panes ' + (activeTab !== 'conversation' ? 'activity-selected' : '')}>
    {conversation}
    {inspector}
    {mobile && project && <PreviewControl key={project.id} projectId={project.id} connected={connected}
     previewRevision={workspace?.preview_revision} onOpenSettings={openPreviewSettings} embedded={{ active: mobile.view === 'previews' }}
     onCount={setPreviewCount}/>}
   </div>
   {terminalDock}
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
