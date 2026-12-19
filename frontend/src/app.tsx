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
import {useOriginalHistory} from './history';
import {useConversationScroll} from './use-conversation-scroll';
import {useAutoCompact} from './auto-compact';
import {useQuota} from './quota';
import {useInstallDeck} from './install-settings';
import {readPreference,resolveChatWidth,resolveQuotaRunners} from './preferences';
import React,{useRef,useState} from 'react';
import {createRoot} from 'react-dom/client';
import {PermissionDock} from './permission-dock';
import {useWorkspaceConnection,useWorkspaceState,useWorkspaceFeedState,useWorkspaceFeed,WorkspaceNotice,quotaApi} from './app-workspace';
import {useSelectedConversation,useSessionSwitchState,createSessionNavigation,useSessionAvailability,createSessionActions,useHistoryNavigation} from './app-session-navigation';
import {useDraftSelection,useComposerDraftState,useComposerMode,useComposerElements,useComposerStorage,pendingInputCallbacks} from './app-composer-state';
import {useProjectTerminalState,useTerminalBridge,HostTerminals,SessionTerminalDock} from './app-terminal';
import {useLayoutMotion,useTranscriptTransition,useLayoutPreferences} from './app-layout';
import {useTranscriptState,useTranscriptPresence,ConversationPane,SessionTranscript,ConversationFeedback,MobileConversationStatus} from './app-transcript';
import {useInspector,WorkspaceTabs,SessionSettings,SessionInspector} from './app-inspector';
import {dismissComposerKeyboard} from './composer-keyboard';
import {useComposerActions} from './app-composer-actions';
import {useAppSidebar,SettingsButton,SessionSidebar} from './app-sidebar';
import {SessionHeader} from './app-header';
import {SessionComposer} from './app-composer';
import {AppDialogs,useAppDialogSettings,useSessionDialogState} from './app-dialogs';
import {bootstrapApp} from './app-bootstrap';
import {useWorkspaceScreen,WorkspaceFrame,HistoryScreen,SessionScreen,SessionAvailabilityNotice} from './app-screen';

function App({authError,offerRemember,pairingFailed}:Awaited<ReturnType<typeof bootstrapApp>>){
 const denied=useRef(!!authError);
 const content=useRef<HTMLDivElement>(null), drawer=useRef<HTMLDialogElement>(null), backdropPressed=useRef(false);
 const [retry,setRetry]=useState(0);
 const volatileDrafts=useRef(new Map<string,{text:string;baseline:string}>());

 const {pairingRequired, setPairingRequired}=useWorkspaceConnection({pairingFailed});
 const installDeck=useInstallDeck();
 const [sidebarMeta,setSidebarMeta]=useState<Navigation>({projects:{},sessions:{}});
 const {decisionSelection, selectionRef, submissionSelection, selectDecision}=useDraftSelection();
 const {w, setW, error, setError, connected, setConnected, busy, setBusy}=useWorkspaceState({authError});
 const autoCompact=useAutoCompact(connected,w?.host_id??'');
 const {openingSession, setOpeningSession, selectionEpoch, sessionSwitch, latestWorkspace}=useSessionSwitchState({w});
 const [quotaRunners,setQuotaRunners]=useState(()=>resolveQuotaRunners(readPreference('quota-runners')));
 const quota=useQuota(quotaApi,connected,quotaRunners);
 const notifications=usePushNotifications(quotaApi);
 const original=useOriginalHistory(connected,setError);
 const {
 draft, setDraft, pending, setPending, selected, setSelected, fresh, setFresh, scope, selectedRef,
 removeImageMotion, images, preview, setPreview, legacy, setLegacy,
 }=useComposerDraftState({setError});
 const {conversation, selectedProject, retainedHistory, claudeLead, receipts, memberDecisions}=useSelectedConversation(w,selected);
 const transcriptState=useTranscriptState(retainedHistory);
 const {transcript, following, historyReady, loadingHistory}=transcriptState;
 const {creationProject,setCreationProject,sessionDialog,setSessionDialog}=useSessionDialogState();
 const [trustBusy,setTrustBusy]=useState(false);
 const {mode, setMode}=useComposerMode();
 const {notificationsOpen,setNotificationsOpen,dictationSettings,setDictationSettings,updateSettings,setUpdateSettings,updates}=useAppDialogSettings();
 const [chatWidth,setChatWidth]=useState(()=>resolveChatWidth(readPreference('chat-width')));
 const terminalState=useProjectTerminalState();
 const {setTerminalPaste,terminalPasteId}=terminalState;
 const [rightTerminalSlot,setRightTerminalSlot]=useState<HTMLElement|null>(null);
 const {
  settingsOpen, setSettingsOpen, font, setFont, split, theme, setTheme, tab, setTab, nav, setNav,
  contentMode, reveal, narrow, sidebarDocked, toggleSidebarPin, globalTerminals, setGlobalTerminals,
  terminalPosition, changeTerminalPosition,
  terminalDock, setTerminalDock, desktopInspectorOpen, setDesktopInspectorOpen,
  mobile, activeTab, chatPaneVisible, mobileInspectorOpen, mobileHeader,
  openProjectTerminal, returnToMobileChat, revealComposer, sessionBodyVisible, showTerminalDock, mobileTerminal,
  showLiveAttention, overlaysClosed, openPreviewSettings,
 }=useWorkspaceScreen({selected, originalSelection:original.selection, openingSession, sessionDialog});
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
 onDraftCleared:()=>dismissComposerKeyboard(composerInput.current),
});
 useLayoutPreferences({font, split, theme, contentMode});
 useWorkspaceFeed({
 authError, offerRemember, setPairingRequired, setW, setError, setConnected, scope, selectedRef, retry,
 ...feed, sendFlight, sendError, denied, choose,
 refreshPending, acknowledge, reconcileRecovery:next=>reconcileRecovery(next),
});
 const scroll=useConversationScroll({
  transcript,following,composerDock,composerWrap,conversationFloat,permissionDock,
  selected,w,tab:activeTab,contentMode,settingsOpen,historyReady,
 });
 const {terminalInventory,terminalScope,terminalSummary,runSnippet,copyTerminalOutput}=useTerminalBridge({
  w, setError, connected, original, setDraft, selected, scope, selectedRef, globalTerminals,
  setTerminalPaste, terminalPasteId, volatileDrafts, openProjectTerminal, returnToMobileChat, revealComposer,
  composerInput, draftRef, projectId:selectedProject?.id,
 });
 const {liveTranscriptActive,newLiveSnapshot,captureSendMotion,displayReplies,visibleReplyTarget,replyCommand}=useTranscriptPresence({
  w, connected, openingSession, original, selected, overlaysClosed, globalTerminals,
  transcript, following, receipts, chatPaneVisible, terminalScope,
 });
 const {
  contextReceipt, leadContext, subagentErrors, activeSubagents, inspectorOpen,
  activityVisible, activity, memberActivity, inspectorTrigger, permissionRows,
 }=useInspector({w, connected, selected, tab:activeTab, content, receipts, openOverride:mobileInspectorOpen??desktopInspectorOpen});
 const {
 availabilityNotice, previousFolder, reviewVisible, reviewScope, reviewStore, changedFiles, reviewLoaded,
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
 const showTerminalTab=!!selectedProject&&!mobile&&terminalPosition==='right';
 const tabs=<WorkspaceTabs {...{
 connected, tab, tabsRef, subagentErrors, activeSubagents, showTerminalTab,
 changeTab:(value)=>{if(value==='terminal')setTerminalDock(true);changeTab(value);},
 }}/>;
 const settingsButton=<SettingsButton {...{settingsOpen,setSettingsOpen,setNav}}/>;
 const {
 selectHistory, continuationIssue, clearPendingNavigation,
 }=useHistoryNavigation({
 w, setError, connected, original, selected, sessionDialog, setGlobalTerminals,
 settingsOpen, setSettingsOpen, nav, setNav, revealComposer, refreshWorkspace,
 sending, cancelSessionSwitch, choose, selectionEpoch,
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
 const chat=<ConversationPane visible={chatPaneVisible} {...{liveTranscriptActive,sessionBodyVisible,conversation,loadingHistory}}>
  <SessionTranscript {...{
   mobile:narrow, history:transcriptState, scroll, w, setError, connected,
   selected, scope, setPreview, mode, transcript, following,
   receipts, terminalInventory, runSnippet, liveTranscriptActive, newLiveSnapshot, displayReplies,
   visibleReplyTarget, replyCommand, memberActivity, conversation, retainedHistory, selectedProject, previousFolder, claudeLead,
  }}/>
  <ConversationFeedback {...{
   connected, mobile:narrow, busy, autoCompact, pending, selected, conversationFloat, scroll,
   receipts, contextReceipt, leadContext, conversation,
  }}/>
  <PermissionDock key={selected} dockRef={permissionDock} rows={permissionRows} connected={connected}
   storageScope={scope.current} composer={composerInput} onError={setError}/>
  <SessionComposer {...{
   decisionSelection, selectDecision, w, setError, connected, busy, quota, original, draft, setDraft,
   mobileStatus:<MobileConversationStatus {...{
    selected, quota, connected, leadContext, autoCompact, contextReceipt, receipts, scroll,
   }}/>,
   pending, selected, scope, selectedRef, removeImageMotion, images, setPreview, legacy, setLegacy,
   sessionDialog, mode, setDictationSettings, settingsOpen, setSettingsOpen, tab:activeTab, nav, setRetry, contentMode,
   composerDock, composerWrap, bindComposerInput, draftRef, following, dictationDrafts, store, narrow,
   receipts, activity, conversation, liveTarget, live, stopping, claudeLead, blocked, imageDrafts, stopMode,
   composerLabel, composerTitle, composerDisabled, touchEnter, composerHelp, keyboardStatus, statusRef,
   lastStatus, stopLead, send, queueControl,
  }}/>
 </ConversationPane>;

 return <WorkspaceFrame {...{root,chatWidth,terminalPosition,sidebarDocked,globalTerminals}} scope={scope.current} blocked={!overlaysClosed}
  sidebar={<SessionSidebar {...{
   sidebarMeta, setSidebarMeta, w, connected, busy, openingSession, original, selected, globalTerminals,
   setGlobalTerminals, nav, setNav, drawer, backdropPressed, narrow, sidebarDocked, toggleSidebarPin,
   sidebarChanged, createConversation, settingsButton, attention, hoverSidebar, sidebarHidden,
   openLiveFromSidebar, openHistoryFromSidebar, terminalCount:countOpenTerminals(terminalInventory.items),
  }}/>}
  hostTerminals={<HostTerminals {...{sidebarMeta,w,opener,terminalInventory,mobile:narrow}}/>}
  originalHistory={<HistoryScreen {...{original,continuationIssue,nav,opener,attentionBubbles}}/>}>
  <SessionScreen
   {...{mobile,activeTab,openingSession,loadingHistory,split,content,connected,changedFiles,activeSubagents}}
   visible={sessionBodyVisible}
   onRetry={selectLiveSession}
   header={<SessionHeader {...{
    w, connected, busy, pending, selected, mode, setUpdateSettings, updates, setTerminalPaste, terminalDock,
    setTerminalDock, terminalPosition, openProjectTerminal, setSettingsOpen, tab, setTab, refreshWorkspace,
    activeSubagents, inspectorOpen, setInspectorOpen:setDesktopInspectorOpen, inspectorTrigger, permissionRows,
    conversation, selectedProject, terminalSummary, receipts, changedFiles, selectedWorking, openSessionDialog,
    opener, mobile:mobileHeader,
   }}/>}
   {...{showLiveAttention,offerRemember}}
   attention={attentionBubbles}
   workspace={w}
   availability={<SessionAvailabilityNotice {...availabilityNotice} {...{connected,busy}} onCreate={createConversation}/>}
   notice={<WorkspaceNotice {...{authError,pairingRequired,setPairingRequired,error,setError,setRetry,...feed,denied}}/>}
   conversation={chat}
   inspector={<SessionInspector {...{
    selectDecision, w, setError, connected, busy, autoCompact, pending, selected, scope, sessionDialog,
    setSessionDialog, mode, settingsOpen, tab:activeTab, nav, setRetry, narrow, mobile:narrow, receipts, memberDecisions,
    inspectorOpen, activityVisible, activity, memberActivity, inspectorTrigger, conversation, retainedHistory,
    previousFolder, reviewVisible, reviewScope, reviewStore, reviewLoaded, selectedWorking, cancel,
    sessionAction, tabs, sessionSettings, showTerminalTab, terminalSlotRef:setRightTerminalSlot,
   }}/>}
   terminalDock={<SessionTerminalDock {...{selected,terminalInventory,selectedProject,copyTerminalOutput}}
    dock={terminalState} open={showTerminalDock} mobile={mobileTerminal}/>}
   terminalPosition={terminalPosition}
   terminalOpen={showTerminalDock&&!!selectedProject}
   terminalHeight={terminalState.terminalHeight}
   setTerminalHeight={terminalState.setTerminalHeight}
   terminalWidth={terminalState.terminalWidth}
   setTerminalWidth={terminalState.setTerminalWidth}
   rightTerminalSlot={rightTerminalSlot}
   project={selectedProject}
   openPreviewSettings={openPreviewSettings}
   terminals={terminalSummary}
  />
  <AppDialogs {...{
   installDeck, w, connected, autoCompact, notifications, notificationsOpen, setNotificationsOpen, selected,
   preview, setPreview, creationProject, sessionDialog, setSessionDialog, dictationSettings, setDictationSettings,
   updateSettings, setUpdateSettings, updates, chatWidth, setChatWidth, terminalPosition, onTerminalPosition:changeTerminalPosition, quotaRunners, setQuotaRunners, settingsOpen, setSettingsOpen, font, setFont,
   theme, setTheme, reveal, root, narrow, conversation, selectedProject, sessionSaved,
  }}/>
 </WorkspaceFrame>;
}
const appProps=await bootstrapApp();
createRoot(document.getElementById('app')!).render(<App {...appProps}/>);
