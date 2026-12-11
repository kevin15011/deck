import './terminal/terminal.css';
import {countOpenTerminals} from './terminal/inventory';
// Preserve the existing stylesheet cascade across component modules.
import './activity.css';
import './indicators.css';
import './sidebar.css';
import './session-loading.css';
import './session-menu.css';
import './review-panel/review.css';
import './font-faces.css';
import './style.css';
import './themes.css';
import './slice.css';
import './calm-workspace.css';
import './mobile-workspace.css';
import type {Navigation} from './sidebar';
import {usePushNotifications} from './push-notifications';
import {useOriginalHistory,OriginalConversation} from './history';
import {SessionLoading} from './session-loading';
import {useConversationScroll} from './use-conversation-scroll';
import {useAutoCompact} from './auto-compact';
import {SecondaryInfoProvider} from './secondary-info';
import {MobileComposerStatus,useQuota} from './quota';
import {contextCompactLimit} from './context-window';
import {useInstallDeck} from './install-settings';
import {BrowserDeviceOffer} from './browser-device';
import {readPreference,resolveChatWidth} from './preferences';
import React,{useRef,useState,useMemo} from 'react';
import {createRoot} from 'react-dom/client';
import {PermissionDock} from './permission-dock';
import {useWorkspaceConnection,useWorkspaceState,useWorkspaceFeedState,useWorkspaceFeed,WorkspaceNotice,quotaApi} from './app-workspace';
import {useSessionSwitchState,createSessionNavigation,useSessionAvailability,createSessionActions,useHistoryNavigation} from './app-session-navigation';
import {useDraftSelection,useComposerDraftState,useComposerMode,useComposerElements,useComposerStorage,pendingInputCallbacks} from './app-composer-state';
import {useTerminalDockState,useTerminalBridge,HostTerminals,SessionTerminalDock} from './app-terminal';
import {useAppLayout,useLayoutMotion,useTranscriptTransition,useLayoutPreferences,useSidebarLayout} from './app-layout';
import {useTranscriptPresence,SessionTranscript,ConversationFeedback,JumpToLatest} from './app-transcript';
import {useInspector,WorkspaceTabs,SessionSettings,SessionInspector} from './app-inspector';
import {useComposerActions} from './app-composer-actions';
import {useAppSidebar,SettingsButton,SessionSidebar} from './app-sidebar';
import {projectTerminalSummary,SessionHeader} from './app-header';
import {MobileNavigation,mobileInspectorTab,type MobileView} from './app-mobile';
import {PreviewControl} from './previews';
import {SessionComposer} from './app-composer';
import {AppDialogs,useAppDialogSettings,useSessionDialogState} from './app-dialogs';
import {bootstrapApp} from './app-bootstrap';

function App({authError='',offerRemember=false,pairingFailed=false}:{authError?:string;offerRemember?:boolean;pairingFailed?:boolean}){
 const selectionEpoch=useRef(0), denied=useRef(!!authError), following=useRef(true);
 const content=useRef<HTMLDivElement>(null), drawer=useRef<HTMLDialogElement>(null), backdropPressed=useRef(false), transcript=useRef<HTMLElement>(null);
 const [retry,setRetry]=useState(0);
 const volatileDrafts=useRef(new Map<string,{text:string;baseline:string}>());

 const {pairingRequired, setPairingRequired}=useWorkspaceConnection({pairingFailed});
 const installDeck=useInstallDeck();
 const [historyReady,setHistoryReady]=useState(false);
 const [positionedHistoryTarget,setPositionedHistoryTarget]=useState<string>();
 const [sidebarMeta,setSidebarMeta]=useState<Navigation>({projects:{},sessions:{}});
 const {decisionSelection, selectionRef, submissionSelection, selectDecision}=useDraftSelection();
 const {w, setW, error, setError, connected, setConnected, busy, setBusy}=useWorkspaceState({authError});
 const autoCompact=useAutoCompact(connected,w?.host_id??'');
 const {openingSession, setOpeningSession, sessionSwitch, latestWorkspace}=useSessionSwitchState({w});
 const quota=useQuota(quotaApi,connected);
 const notifications=usePushNotifications(quotaApi);
 const original=useOriginalHistory(connected,setError);
 const [continuationIssue,setContinuationIssue]=useState('');
 const {
 draft, setDraft, pending, setPending, selected, setSelected, fresh, setFresh, scope, selectedRef,
 removeImageMotion, images, preview, setPreview, legacy, setLegacy,
 }=useComposerDraftState({setError});
 const {creationProject,setCreationProject,sessionDialog,setSessionDialog}=useSessionDialogState();
 const [trustBusy,setTrustBusy]=useState(false);
 const {mode, setMode}=useComposerMode();
 const {notificationsOpen,setNotificationsOpen,dictationSettings,setDictationSettings,updateSettings,setUpdateSettings,updates}=useAppDialogSettings();
 const [chatWidth,setChatWidth]=useState(()=>resolveChatWidth(readPreference('chat-width')));
 const {
 globalTerminals, setGlobalTerminals, terminalPaste, setTerminalPaste, terminalPasteId, terminalSelections,
 setTerminalSelections, terminalDock, setTerminalDock, terminalHeight, setTerminalHeight,
 }=useTerminalDockState();
 const {
 settingsOpen, setSettingsOpen, font, setFont, split, theme, setTheme, tab, setTab, nav, setNav,
 sidebarPinned, setSidebarPinned, contentMode, setContentMode, reveal,
 }=useAppLayout();
 const {narrow, sidebarDocked, toggleSidebarPin}=useSidebarLayout({setNav, sidebarPinned, setSidebarPinned});
 const [mobileNavigation,setMobileNavigation]=useState<{session:string;view:MobileView}>();
 const mobileView=mobileNavigation?.session===selected ? mobileNavigation.view : 'chat';
 const mobileChat=!narrow||mobileView==='chat';
 const inspectorTab=narrow ? mobileInspectorTab(mobileView) : undefined;
 const activeTab=narrow ? inspectorTab??(mobileChat?'conversation':mobileView) : tab;
 const [previewCount,setPreviewCount]=useState<{projectId:string;count:number}>();
 function selectMobileView(view:MobileView) {
  setMobileNavigation({session:selected,view});
  if(view==='terminals')setTerminalDock(true);
 }
 const {composerDock, permissionDock, conversationFloat, composerWrap, composerInput, bindComposerInput}=useComposerElements();
 const {root, tabsRef}=useLayoutMotion({chatWidth, tab:activeTab});
 const feed=useWorkspaceFeedState();
 const {refreshWorkspace}=feed;
 const {sendFlight,sendError,draftRef,pendingRef,sending,dictationDrafts,store}=useComposerStorage({w, draft, setDraft, pending, selected, scope, selectedRef, volatileDrafts});
 const {
 cancelSessionSwitch, choose, selectLiveSession,
 }=createSessionNavigation({
 submissionSelection, selectDecision, w, openingSession, setOpeningSession, sessionSwitch, latestWorkspace,
 original, setDraft, setPending, setSelected, setFresh, scope, selectedRef, images, setPreview, setMode,
 setGlobalTerminals, setTerminalPaste, volatileDrafts, setSettingsOpen, setNav, draftRef, pendingRef,
 sending, following, selectionEpoch,
});
 useTranscriptTransition({selected, transcript});
 const {refreshPending,clearPending,acknowledge}=pendingInputCallbacks({
 selectionRef, submissionSelection, selectDecision, setDraft, setPending, scope, selectedRef, images,
 volatileDrafts, draftRef, pendingRef,
});
 useLayoutPreferences({font, split, theme, contentMode});
 useWorkspaceFeed({
 authError, offerRemember, setPairingRequired, setW, setError, setConnected, scope, selectedRef, retry,
 ...feed, sendFlight, sendError, denied, choose,
 refreshPending, acknowledge, reconcileRecovery:next=>reconcileRecovery(next),
});
 const {jumpToken,awayFromLatest,followTranscript,onNewest,onGap,jumpToLatest}=useConversationScroll({
  transcript,following,composerDock,composerWrap,conversationFloat,permissionDock,
  selected,w,tab:activeTab,contentMode,settingsOpen,historyReady,
 });
 const receipts=w?.receipts.filter(r=>r.session===selected)||[];
 const memberDecisions=useMemo(()=>w?.receipts.filter(r=>r.session===selected).flatMap(r=>r.decisions)??[],[w,selected]);
 const notificationSession=original.selection?.session||selected;
 const {terminalInventory,terminalScope,runSnippet,copyTerminalOutput}=useTerminalBridge({
 w, setError, connected, original, setDraft, selected, scope, selectedRef, globalTerminals,
 setTerminalPaste, terminalPasteId, volatileDrafts, setTerminalDock, setTab, contentMode, setContentMode,
 composerInput, draftRef, narrow,
});
 const {
 notificationVisible, liveChatVisible, newLiveSnapshot, captureSendMotion, displayReplies,
 visibleReplyTarget, replyCommand,
 }=useTranscriptPresence({
 w, connected, openingSession, original, selected, sessionDialog, globalTerminals, settingsOpen, nav,
 transcript, following, receipts, notificationSession, terminalScope,
});
 const {
 contextReceipt, leadContext, subagentErrors, activeSubagents, inspectorOpen, setInspectorOpen,
 activityVisible, activity, memberActivity, inspectorTrigger, permissionRows,
 }=useInspector({w, connected, selected, tab:activeTab, content, receipts, openOverride:narrow ? !!inspectorTab : undefined});
 const conversation=w?.sessions.find(s=>s.id===selected);
 const retainedHistory=!!(conversation?.original||conversation?.imported_history);
 const selectedProject=conversation?.project;
 const terminalSummary=projectTerminalSummary(terminalInventory.items,selectedProject?.id);
 const claudeLead=mode==='session_v1'&&conversation?.contract?.members.lead?.runnerId==='claude';
 const {
 currentFolder, previousFolder, reviewVisible, reviewScope, reviewStore, changedFiles, reviewLoaded,
 selectedAvailability, selectedTeamAvailability, projectTrusted, working, selectedWorking,
 }=useSessionAvailability({
 w, connected, original, selected, settingsOpen, tab:activeTab, denied, receipts, inspectorOpen, conversation,
 selectedProject,
});
 const {
 liveTarget, live, stopping, blocked, imageDrafts, stopMode, composerLabel, composerTitle,
 composerDisabled, touchEnter, composerHelp, keyboardStatus, statusRef, lastStatus, reconcileRecovery,
 stopLead, send, cancel,
 }=useComposerActions({
 selectionRef, submissionSelection, w, setW, setError, connected, setConnected, busy, setBusy, original,
 draft, setDraft, pending, setPending, selected, fresh, scope, selectedRef, images, preview, sessionDialog,
 trustBusy, mode, volatileDrafts, settingsOpen, nav, composerInput, sendFlight, sendError, draftRef,
 pendingRef, sending, denied, following, refreshPending, clearPending, acknowledge, receipts,
 captureSendMotion, inspectorOpen, selectedAvailability, selectedTeamAvailability, projectTrusted, working,
 selectionEpoch,
});
 const {
 trust, openSessionDialog, sidebarChanged, createConversation, sessionSaved, sessionAction, queueControl,
 changeTab,
 }=createSessionActions({
 w, setW, setError, busy, selected, selectedRef, setCreationProject, setSessionDialog, trustBusy,
 setTrustBusy, setGlobalTerminals, setTab, setNav, refreshWorkspace, store, choose,
 selectedProject, projectTrusted, selectionEpoch, clearPendingNavigation:()=>clearPendingNavigation(),
});
 const tabs=<WorkspaceTabs {...{
 connected, tab, tabsRef, subagentErrors, activeSubagents, changeTab,
 }}/>;
 const settingsButton=<SettingsButton {...{settingsOpen,setSettingsOpen,setNav}}/>;
 const {
 selectHistory, clearPendingNavigation,
 }=useHistoryNavigation({
 w, setError, connected, original, setContinuationIssue, selected, sessionDialog, setGlobalTerminals,
 settingsOpen, setSettingsOpen, setTab, nav, setNav, contentMode, setContentMode, refreshWorkspace,
 sending, cancelSessionSwitch, choose, narrow, selectionEpoch,
});
 const sessionSettings=<SessionSettings {...{
 setError, connected, busy, pending, selected, fresh, setFresh, selectedRef, trustBusy, mode, setMode,
 pendingRef, store, conversation, selectedTeamAvailability, projectTrusted, working, trust,
 openSessionDialog,
 }}/>;
 const {
 attention, hoverSidebar, sidebarHidden, openLiveFromSidebar, openHistoryFromSidebar, opener,
 attentionBubbles,
 }=useAppSidebar({
 sidebarMeta, w, connected, openingSession, notificationsOpen, original, selected, preview, sessionDialog,
 globalTerminals, settingsOpen, nav, setNav, drawer, selectLiveSession, narrow, sidebarDocked,
 inspectorOpen, selectHistory,
});
 const sessionBodyVisible=!globalTerminals&&(!original.selection||!!openingSession);
 // Mobile workspace views gate transcript effects while push presence follows session selection.
 const liveTranscriptActive=mobileChat&&liveChatVisible;
 const sidebarReplySession=liveTranscriptActive&&sessionBodyVisible&&conversation&&(!retainedHistory||historyReady)
  ? selected : undefined;
 return <SecondaryInfoProvider scopeKey={scope.current} blocked={settingsOpen||nav||!!sessionDialog}><div ref={root} data-chat-width={chatWidth} data-sidebar-docked={sidebarDocked?'true':undefined} className="workbench"><a className="skip" href={globalTerminals?'#host-terminals':'#conversation'}>Skip to {globalTerminals?'terminals':'conversation'}</a>
<SessionSidebar {...{
 sidebarMeta, setSidebarMeta, w, connected, busy, openingSession, original, selected, globalTerminals,
 setGlobalTerminals, nav, setNav, drawer, backdropPressed, narrow, sidebarDocked, toggleSidebarPin,
 sidebarChanged, createConversation, settingsButton, attention, hoverSidebar, sidebarHidden,
 openLiveFromSidebar, openHistoryFromSidebar,
 terminalCount: countOpenTerminals(terminalInventory.items),
 }}/>
 {globalTerminals&&<HostTerminals {...{sidebarMeta,w,opener,terminalInventory,mobile:narrow}}/>}
 {original.selection&&!globalTerminals&&<OriginalConversation key={original.selection.session} name={original.pages[original.selection.project]?.sessions.find(s=>s.sessionId===original.selection?.session)?.title} selection={original.selection} continuationIssue={continuationIssue} navigationOpen={nav} navigationOpener={opener} attentionBubbles={attentionBubbles}/>}
 <div hidden={!sessionBodyVisible} data-live-session-opening={openingSession?true:undefined} data-mobile-workspace={narrow?'':undefined} className={'app-body'+(retainedHistory&&!historyReady?' session-opening':'')+' content-both'} style={{'--pane-split':split+'%'} as React.CSSProperties}><SessionHeader {...{
 w, connected, busy, pending, selected, mode, setUpdateSettings, updates, setTerminalPaste, terminalDock,
 setTerminalDock, setSettingsOpen, tab, setTab, refreshWorkspace, activeSubagents, inspectorOpen,
 setInspectorOpen, inspectorTrigger, permissionRows, conversation, selectedProject,
 terminalSummary, receipts, changedFiles, selectedWorking, openSessionDialog, opener,
 mobile:narrow ? {switchSession:()=>setNav(true),openActivity:()=>selectMobileView('activity')} : undefined,
 }}/>
 {!original.selection&&attentionBubbles}
 {offerRemember&&w&&<BrowserDeviceOffer connected={connected}/>}
 {conversation&&selectedAvailability&&<div className="error app-error" role="alert">{selectedAvailability}{previousFolder&&currentFolder&&<button type="button" className="quiet" disabled={!connected||busy} onClick={()=>void createConversation(currentFolder.id)}>Start a session in the current folder</button>}</div>}
 
 <div className="session-panes" data-mobile-view={narrow ? mobileView : undefined}>
<WorkspaceNotice {...{
 authError, pairingRequired, setPairingRequired, error, setError, setRetry,
 ...feed, denied,
 }}/>
 <div ref={content} inert={!!openingSession} className={'panes slice-panes '+(activeTab!=='conversation'?'activity-selected':'')}>
 <main className="chat-pane" id="panel-conversation" aria-label="Conversation" hidden={!mobileChat} data-sidebar-reply-session={sidebarReplySession}><SessionTranscript {...{
 mobile:narrow, setHistoryReady, positionedHistoryTarget, setPositionedHistoryTarget, w, setError, connected, original,
 selected, scope, setPreview, mode, transcript, following, jumpToken, followTranscript, onNewest, onGap,
 receipts, terminalInventory, runSnippet:(snippet:string)=>{if(narrow)selectMobileView('terminals');runSnippet(snippet);}, notificationVisible:mobileChat&&notificationVisible, liveChatVisible:liveTranscriptActive, newLiveSnapshot,
 displayReplies, visibleReplyTarget, replyCommand, memberActivity, conversation, retainedHistory,
 selectedProject, previousFolder, claudeLead,
 }}/><ConversationFeedback {...{
 connected, mobile:narrow, busy, autoCompact, pending, selected, conversationFloat, awayFromLatest, jumpToLatest,
 receipts, contextReceipt, leadContext, conversation,
 }}/><PermissionDock key={selected} dockRef={permissionDock} rows={permissionRows} connected={connected} storageScope={scope.current} composer={composerInput} onError={setError}/><SessionComposer {...{
 decisionSelection, selectDecision, w, setError, connected, busy, quota, original, draft, setDraft,
 statusLine:narrow?<div className="mobile-composer-status-row">
  <MobileComposerStatus key={selected} quota={quota} connected={connected} observation={leadContext}
   compactLimit={contextCompactLimit(leadContext,autoCompact.data)}
   resetKey={String(contextReceipt ? receipts.indexOf(contextReceipt)+1 : 1)}/>
  {awayFromLatest&&<JumpToLatest onClick={jumpToLatest}/>}
 </div>:undefined,
 pending, selected, scope, selectedRef, removeImageMotion, images, setPreview, legacy, setLegacy,
 sessionDialog, mode, setDictationSettings, settingsOpen, setSettingsOpen, tab:activeTab, nav, setRetry, contentMode,
 composerDock, composerWrap, bindComposerInput, draftRef, following, dictationDrafts, store, narrow,
 receipts, activity, conversation, liveTarget, live, stopping, claudeLead, blocked, imageDrafts, stopMode,
 composerLabel, composerTitle, composerDisabled, touchEnter, composerHelp, keyboardStatus, statusRef,
 lastStatus, stopLead, send, queueControl,
 }}/></main>
 <SessionInspector {...{
 selectDecision, w, setError, connected, busy, autoCompact, pending, selected, scope, sessionDialog,
 setSessionDialog, mode, settingsOpen, tab:activeTab, nav, setRetry, narrow, mobile:narrow, receipts, memberDecisions,
 inspectorOpen, activityVisible, activity, memberActivity, inspectorTrigger, conversation, retainedHistory,
 previousFolder, reviewVisible, reviewScope, reviewStore, reviewLoaded, selectedWorking, cancel,
 sessionAction, tabs, sessionSettings,
 }}/>
 {narrow&&selectedProject&&<PreviewControl key={selectedProject.id} projectId={selectedProject.id}
  connected={connected} previewRevision={w?.preview_revision} onOpenSettings={()=>setSettingsOpen(true)}
  embedded={{active:mobileView==='previews'}} onCount={setPreviewCount}/>}
 </div>
 {terminalDock&&selectedProject&&sessionBodyVisible&&<SessionTerminalDock {...{
 selected, terminalPaste, setTerminalPaste, terminalSelections, setTerminalSelections, terminalHeight,
 setTerminalHeight, terminalInventory, selectedProject,
 mobile:narrow?{active:mobileView==='terminals'}:undefined,
 copyTerminalOutput:(output:string)=>{if(narrow)selectMobileView('chat');copyTerminalOutput(output);},
 }}/>}
 {openingSession&&<SessionLoading name={openingSession.name} error={openingSession.error} onRetry={()=>selectLiveSession(openingSession.id)}/>}</div>
 {narrow&&<MobileNavigation view={mobileView} onSelect={selectMobileView} hasProject={!!selectedProject}
  counts={{
   terminals:terminalSummary.terminalCount,
   previews:previewCount&&previewCount.projectId===selectedProject?.id ? previewCount.count : 0,
   files:changedFiles,
   team:activeSubagents,
  }}
  terminalStatus={terminalSummary.projectTerminalStatus}
  terminalBadges={terminalSummary.projectTerminalStatuses.map(status=><span key={status.state} aria-hidden="true" className="terminal-badge" data-state={status.state}>{status.mark}</span>)}/>}
 </div> <AppDialogs {...{
 installDeck, w, connected, autoCompact, notifications, notificationsOpen, setNotificationsOpen, selected,
 preview, setPreview, creationProject, sessionDialog, setSessionDialog, dictationSettings,
 setDictationSettings, updateSettings, setUpdateSettings, updates, chatWidth, setChatWidth, settingsOpen,
 setSettingsOpen, font, setFont, theme, setTheme, reveal, root, narrow, conversation, selectedProject,
 sessionSaved,
 }}/></div></SecondaryInfoProvider>;
}
const appProps=await bootstrapApp();
createRoot(document.getElementById('app')!).render(<App {...appProps}/>);
