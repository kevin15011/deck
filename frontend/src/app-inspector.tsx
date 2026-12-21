import { useActivity, ActivityTimeline } from './activity';
import { subagentErrorCount, workerCounts } from './sidebar-state';
import { Subagents } from './subagents';
import { Inspector } from './inspector';
import { StatusIndicator } from './status-indicator';
import { contextReading, leadContextReceipt } from './context-window';
import { useAutoCompact } from './auto-compact';
import { SessionConfiguration } from './session-configuration';
import { useConversationReview } from './use-conversation-review';
import React, { useRef, useMemo } from 'react';
import { active, request, load, type Workspace, type Receipt, type Mode, type Session } from './api';
import { pendingPermissionRows } from './permission-dock';
import { SessionDecisions, type DecisionSelection } from './decisions';
import { usePanelMotion } from './motion';

const ReviewPanel = React.lazy(() =>
 import('./review-panel/panel').catch(() => ({
  default: () => (
   <p className="review-message" role="alert">
    Review could not load. Reload Deck to load the current browser assets.
   </p>
  ),
 })),
);

type UseInspectorOptions = {
 w: Workspace | undefined;
 connected: boolean;
 selected: string;
 tab: string;
 content: React.RefObject<HTMLDivElement | null>;
 receipts: Receipt[];
 openOverride: boolean;
};

export function useInspector({ w, connected, selected, tab, content, receipts, openOverride }: UseInspectorOptions) {
 const contextReceipt = leadContextReceipt(
  w?.sessions.find((s) => s.id === selected),
  receipts,
 );
 const leadContext = contextReading(
  contextReceipt?.context,
  contextReceipt?.attempt,
  contextReceipt?.thread,
  contextReceipt?.turn,
 );
 const subagentErrors = w ? subagentErrorCount(w, selected) : 0;
 const activeSubagents = w ? workerCounts(w, selected).active : 0;

 const inspectorOpen = openOverride;
 const activityVisible = inspectorOpen && tab === 'activity';
 const memberRunning = w?.tasks.some((t) => t.session === selected && t.attempts.at(-1)?.phase === 'running');
 const activity = useActivity(
  selected,
  connected && (activityVisible || receipts.some(active) || !!memberRunning),
 );
 const memberSteps = activity.page?.members;
 const memberActivity = useMemo(() => new Map(memberSteps?.map((step) => [step.task, step])), [memberSteps]);
 const inspectorTrigger = useRef<HTMLElement | null>(null);
 const permissionRows = useMemo(
  () => pendingPermissionRows(selected, w?.receipts ?? [], w?.tasks ?? []),
  [selected, w],
 );
 usePanelMotion(content, tab);
 return {
  contextReceipt,
  leadContext,
  subagentErrors,
  activeSubagents,
  inspectorOpen,
  activityVisible,
  activity,
  memberActivity,
  inspectorTrigger,
  permissionRows,
 };
}

type WorkspaceTabsProps = {
 connected: boolean;
 tab: string;
 tabsRef: React.RefObject<HTMLDivElement | null>;
 subagentErrors: number;
 activeSubagents: number;
 showTerminalTab?: boolean;
 changeTab: (value: string) => void;
};

export function WorkspaceTabs({
 connected,
 tab,
 tabsRef,
 subagentErrors,
 activeSubagents,
 showTerminalTab = false,
 changeTab,
}: WorkspaceTabsProps) {
 const tabList = showTerminalTab ? ['activity', 'subagents', 'review', 'terminal'] : ['activity', 'subagents', 'review'];
 return (
  <div
   ref={tabsRef}
   className="workspace-tabs"
   role="tablist"
   aria-label="Workspace views"
   onKeyDown={(e) => {
    if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
     e.preventDefault();
     const buttons = Array.from(e.currentTarget.querySelectorAll('button')).filter(
      (button) => button.getClientRects().length > 0,
     );
     const at = buttons.indexOf(e.target as HTMLButtonElement);
     const next =
      e.key === 'Home'
       ? 0
       : e.key === 'End'
         ? buttons.length - 1
         : (at + (e.key === 'ArrowLeft' ? -1 : 1) + buttons.length) % buttons.length;
     buttons[next]?.click();
     buttons[next]?.focus();
    }
   }}
  >
   {tabList.map((t) => (
    <button
     key={t}
     className={t === 'conversation' ? 'chat-tab' : undefined}
     role="tab"
     id={'tab-' + t}
     aria-selected={tab === t}
     aria-label={t === 'subagents' ? 'Subagents' : undefined}
     aria-describedby={t === 'subagents' ? 'subagents-status' : undefined}
     aria-controls={'panel-' + t}
     tabIndex={tab === t ? 0 : -1}
     onClick={() => changeTab(t)}
    >
     {t === 'conversation' ? (
      'Conversation'
     ) : t === 'review' ? (
      'Review'
     ) : t === 'terminal' ? (
      'Terminal'
     ) : t === 'subagents' ? (
      <>
       <span className="subagents-tab-title">
        Subagents
        <span className="tab-working" aria-hidden="true">
         {activeSubagents > 0 && (
          <>
           {connected && <StatusIndicator state="running" />}
           <span className="tab-worker-count">{activeSubagents}</span>
          </>
         )}
         {subagentErrors > 0 && <StatusIndicator state="failed" />}
         {!connected && <span className="tab-stale">stale</span>}
        </span>
       </span>
       <span id="subagents-status" className="sr-only" role="status">
        {connected
         ? `${activeSubagents} active subagents`
         : `Stale: ${activeSubagents} last known active subagents`}
        {subagentErrors > 0 ? `; ${subagentErrors} unresolved errors` : ''}
       </span>
      </>
     ) : (
      'Activity'
     )}
    </button>
   ))}
  </div>
 );
}

type SessionSettingsProps = {
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 busy: boolean;
 pending: string;
 selected: string;
 fresh: boolean;
 setFresh: React.Dispatch<React.SetStateAction<boolean>>;
 selectedRef: React.RefObject<string>;
 trustBusy: boolean;
 mode: Mode;
 setMode: React.Dispatch<React.SetStateAction<Mode>>;
 pendingRef: React.RefObject<string>;
 store: (key: string, value: string) => void;
 conversation: Workspace['sessions'][number] | undefined;
 selectedTeamAvailability: string | null | undefined;
 projectTrusted: boolean;
 working: boolean;
 trust: (trusted: boolean) => Promise<void>;
 openSessionDialog: (value: 'new' | 'assignments' | 'transition') => void;
};

export function SessionSettings({
 setError,
 connected,
 busy,
 pending,
 selected,
 fresh,
 setFresh,
 selectedRef,
 trustBusy,
 mode,
 setMode,
 pendingRef,
 store,
 conversation,
 selectedTeamAvailability,
 projectTrusted,
 working,
 trust,
 openSessionDialog,
}: SessionSettingsProps) {
 return (
  <>
   {mode !== 'session_v1' && (
    <SessionConfiguration
     key={selected}
     session={selected}
     connected={connected}
     blocked={busy || !!pending || working}
     onSelected={(m, newExecution) => {
      if (pendingRef.current || selectedRef.current !== selected) return;
      setMode(m);
      store('mode', m);
      if (newExecution) {
       setFresh(true);
       store('fresh', 'true');
      }
     }}
    />
   )}
   {mode !== 'session_v1' && (
    <>
     <div className="composer-mode">
      <label>
       Mode{' '}
       <select
        aria-label="Execution mode"
        value={mode}
        disabled={busy || !!pending}
        onChange={(e) => {
         const mode = e.target.value as Mode;
         setMode(mode);
         if (mode === 'team' || mode === 'developer' || mode.startsWith('ordinary_')) {
          setFresh(true);
          store('fresh', 'true');
         }
         try {
          store('mode', mode);
         } catch (err) {
          setError(String(err));
         }
        }}
       >
        <option value="read_only">Read-only</option>
        <option value="reviewed_edit">Reviewed edits</option>
        <option value="team">Team investigation</option>
        <option value="developer">Developer change</option>
        <option value="ordinary_read_only_v1">Developer session · read-only</option>
        <option value="ordinary_reviewed_v1">Developer session · review each edit</option>
       </select>
      </label>
      {(mode === 'reviewed_edit' || mode === 'developer' || mode === 'ordinary_reviewed_v1') && (
       <label>
        <input
         type="checkbox"
         checked={projectTrusted}
         disabled={!connected || trustBusy}
         onChange={(e) => void trust(e.target.checked)}
        />
        Trust this project for reviewed editing
       </label>
      )}
      {projectTrusted && (
       <button type="button" className="quiet" disabled={trustBusy} onClick={() => void trust(false)}>
        Revoke edit trust
       </button>
      )}
     </div>
     {mode === 'team' && (
      <p className="activity-meta">
       {selectedTeamAvailability ||
        'Codex Lead · admitted Investigator. Fresh execution required. Reports are evidence, not independent verification.'}
      </p>
     )}
     {(mode === 'reviewed_edit' || mode === 'developer' || mode === 'ordinary_reviewed_v1') && (
      <p className="activity-meta">Trust enables this mode. Every file change still requires Allow once.</p>
     )}
     <label className="activity-meta">
      <input
       type="checkbox"
       checked={fresh}
       disabled={busy || !!pending || mode.startsWith('ordinary_')}
       onChange={(e) => {
        setFresh(e.target.checked);
        store('fresh', String(e.target.checked));
       }}
      />
      Start new execution without native context
     </label>
     {!fresh && (
      <p className="activity-meta">
       {conversation?.native
        ? 'Continue the saved native context.'
        : 'The first execution starts a new native context. Missing or released context requires an explicit new execution.'}
      </p>
     )}
    </>
   )}
   {mode === 'session_v1' && (
    <section aria-label="Session controls">
     <button
      type="button"
      className="quiet"
      disabled={busy || !!pending}
      onClick={() => openSessionDialog('assignments')}
     >
      Session assignments
     </button>
     <button
      type="button"
      className="quiet"
      disabled={!connected}
      onClick={() =>
       void request('POST', `/api/sessions/${encodeURIComponent(selected)}/grants/revoke`, {}).catch((e) =>
        setError(String(e)),
       )
      }
     >
      Revoke session grants
     </button>
    </section>
   )}
  </>
 );
}

type SessionInspectorProps = {
 selectDecision: (value: DecisionSelection | undefined) => void;
 w: Workspace | undefined;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 busy: boolean;
 autoCompact: ReturnType<typeof useAutoCompact>;
 pending: string;
 selected: string;
 scope: React.RefObject<string>;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 setSessionDialog: React.Dispatch<React.SetStateAction<'new' | 'assignments' | 'transition' | null>>;
 mode: Mode;
 settingsOpen: boolean;
 tab: string;
 nav: boolean;
 setRetry: React.Dispatch<React.SetStateAction<number>>;
 narrow: boolean;
 mobile: boolean;
 receipts: Receipt[];
 memberDecisions: import('./api').Decision[];
 inspectorOpen: boolean;
 activityVisible: boolean;
 activity: ReturnType<typeof useActivity>;
 memberActivity: Map<string, import('./activity-model').Step>;
 inspectorTrigger: React.RefObject<HTMLElement | null>;
 conversation: Workspace['sessions'][number] | undefined;
 retainedHistory: boolean;
 previousFolder: boolean;
 reviewVisible: boolean;
 reviewScope: string;
 reviewStore: ReturnType<typeof useConversationReview>['reviewStore'];
 reviewLoaded: boolean;
 selectedWorking: boolean;
 cancel: (id: string) => Promise<boolean>;
 sessionAction: (action: 'release' | 'remove') => Promise<void>;
 tabs: React.ReactNode;
 sessionSettings: React.JSX.Element;
 showTerminalTab?: boolean;
 terminalSlotRef?: React.Ref<HTMLElement>;
};

export function SessionInspector({
 selectDecision,
 w,
 setError,
 connected,
 busy,
 autoCompact,
 pending,
 selected,
 scope,
 sessionDialog,
 setSessionDialog,
 mode,
 settingsOpen,
 tab,
 nav,
 setRetry,
 narrow,
 mobile,
 receipts,
 memberDecisions,
 inspectorOpen,
 activityVisible,
 activity,
 memberActivity,
 inspectorTrigger,
 conversation,
 retainedHistory,
 previousFolder,
 reviewVisible,
 reviewScope,
 reviewStore,
 reviewLoaded,
 selectedWorking,
 cancel,
 sessionAction,
 tabs,
 sessionSettings,
 showTerminalTab = false,
 terminalSlotRef,
}: SessionInspectorProps) {
 const panels = (
   <div className="workspace-stack">
    {' '}
    <section
     className="workspace-panel"
     hidden={tab !== 'activity'}
     id="panel-activity"
     role={mobile ? undefined : "tabpanel"}
     aria-label={mobile ? "Activity" : undefined}
     aria-labelledby={mobile ? undefined : "tab-activity"}
    >
     <div className="activity-view">
      <section className="activity-content" tabIndex={0}>
       {mode === 'session_v1' && (
        <SessionDecisions
         session={selected}
         connected={connected}
         busy={busy || !!pending}
         revision={
          (w?.decision_revisions?.[selected] ?? 0) +
          ':' +
          (w?.receipts
           .filter((r) => r.session === selected)
           .map((r) => r.id + ':' + r.revision)
           .join(',') ?? '')
         }
         onReply={selectDecision}
         onClear={() => selectDecision(undefined)}
         onError={setError}
        />
       )}
       {mode !== 'session_v1' && <section aria-label="Session controls">{sessionSettings}</section>}
       <div className="session-actions">
        <button
         className="quiet"
         disabled={!connected || !conversation?.native || selectedWorking || !!pending}
         onClick={() => void sessionAction('release')}
        >
         Release saved native context
        </button>
        <button
         className="quiet"
         disabled={!connected || (w?.sessions.length || 0) <= 1 || selectedWorking || !!pending}
         onClick={() => void sessionAction('remove')}
        >
         Remove local conversation
        </button>
       </div>
       <ActivityTimeline
        visible={activityVisible}
        activity={activity}
        receipts={receipts}
        session={selected}
        connected={connected}
        onError={setError}
        onCancel={cancel}
       />
      </section>
     </div>
    </section>
    <section
     className="workspace-panel"
     hidden={tab !== 'subagents'}
     id="panel-subagents"
     role={mobile ? undefined : "tabpanel"}
     aria-label={mobile ? "Team" : undefined}
     aria-labelledby={mobile ? undefined : "tab-subagents"}
    >
     <Subagents
      autoCompact={autoCompact.data}
      steps={memberActivity}
      onRefresh={() => setRetry((v) => v + 1)}
      unassigned={
       !!conversation?.contract && !Object.keys(conversation.contract.members).some((id) => id !== 'lead')
      }
      onAssignments={() => setSessionDialog('assignments')}
      key={scope.current}
      historySession={retainedHistory}
      tasks={w?.tasks ?? []}
      decisions={memberDecisions}
      session={selected}
      visible={!settingsOpen && !nav && !sessionDialog && tab === 'subagents' && inspectorOpen}
      connected={connected}
      onError={setError}
     />
    </section>
    <section
     className="workspace-panel review-pane"
     hidden={tab !== 'review'}
     id="panel-review"
     role={mobile ? undefined : "tabpanel"}
     aria-label={mobile ? "Files" : undefined}
     aria-labelledby={mobile ? undefined : "tab-review"}
    >
     {reviewLoaded && reviewScope ? (
      <React.Suspense
       fallback={
        <p className="review-message" role="status">
         Opening Review…
        </p>
       }
      >
       <ReviewPanel key={reviewScope} store={reviewStore} scope={reviewScope} visible={reviewVisible} />
      </React.Suspense>
     ) : (
      reviewVisible && (
       <p className="review-message" role="status">
        {previousFolder
         ? 'This conversation belongs to the previous copy of this folder.'
         : 'Review is unavailable.'}
       </p>
      )
     )}
    </section>
    {showTerminalTab && !mobile && (
     <section
      ref={terminalSlotRef}
      className="workspace-panel terminal-inspector-panel"
      hidden={tab !== 'terminal'}
      id="panel-terminal"
      role="tabpanel"
      aria-labelledby="tab-terminal"
     />
    )}
   </div>
 );
 if (mobile) return <section id="session-inspector" className="workspace-pane mobile-inspector"
  aria-label="Session inspector" hidden={!inspectorOpen}>
  {panels}
 </section>;
 return <Inspector key={scope.current} scope={scope.current} session={selected} open={inspectorOpen} narrow={narrow} returnFocus={inspectorTrigger}>
  {tabs}
  {panels}
 </Inspector>;
}
