import { PreviewControl } from './previews';
import { TerminalBadges, type projectTerminalSummary } from './app-terminal';
import type { PasteRequest } from './terminal/bridges';
import { UpdateIndicator, useUpdates } from './updates';
import { ApprovalChip } from './session-approvals';
import { SessionMenu } from './session-menu';
import { SessionBranch } from './session-branch';
import React, { useState } from 'react';
import { MobileSheet } from './app-mobile';
import { type Workspace, type Mode, type Receipt } from './api';
import type { TerminalPosition } from './preferences';

type SessionHeaderProps = {
 receipts: Receipt[];
 terminalSummary: ReturnType<typeof projectTerminalSummary>;
 w: Workspace | undefined;
 connected: boolean;
 busy: boolean;
 pending: string;
 selected: string;
 mode: Mode;
 setUpdateSettings: React.Dispatch<React.SetStateAction<boolean>>;
 updates: ReturnType<typeof useUpdates>;
 setTerminalPaste: React.Dispatch<React.SetStateAction<(PasteRequest & { session: string }) | undefined>>;
 terminalDock: boolean;
 setTerminalDock: React.Dispatch<React.SetStateAction<boolean>>;
 terminalPosition: TerminalPosition;
 openProjectTerminal: () => void;
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 tab: string;
 setTab: (value: string) => void;
 refreshWorkspace: () => Promise<Workspace>;
 activeSubagents: number;
 inspectorOpen: boolean;
 setInspectorOpen: React.Dispatch<React.SetStateAction<boolean>>;
 inspectorTrigger: React.RefObject<HTMLElement | null>;
 permissionRows: { decision: import('./api').Decision; origin: string }[];
 conversation: Workspace['sessions'][number] | undefined;
 selectedProject: Workspace['sessions'][number]['project'];
 changedFiles: number | undefined;
 selectedWorking: boolean;
 openSessionDialog: (value: 'new' | 'assignments' | 'transition') => void;
 opener: React.ReactNode;
 mobile?: { switchSession: () => void; openActivity: () => void };
};

function SessionIdentity({ receipts, conversation, selected, selectedWorking, compact, title, projectRoot }: Pick<SessionHeaderProps,
 'receipts' | 'conversation' | 'selected' | 'selectedWorking'> & { compact: boolean; title: string; projectRoot: string | undefined }) {
 const headerReceipt = receipts.filter((receipt) => receipt.model && receipt.recalled_ms === undefined).at(-1);
 const lead = conversation?.contract?.members.lead;
 const headerRunner = headerReceipt
  ? headerReceipt.presentation?.recorded_runner
  : lead?.runnerId;
 const headerModel = headerReceipt?.model || lead?.modelId || 'Model pending';
 const headerEffort = headerReceipt
  ? headerRunner === 'agy'
    ? headerReceipt.configuration?.session_contract?.members.lead?.thinking
    : headerReceipt.presentation?.reasoning?.effort
  : lead?.thinking;
 return (
   <div className="session-identity">
    <img className="agent-avatar" src="/avatars/lead.png" width="32" height="32" alt="" />
    <div className="session-identity-text">
     <div className="session-title-line">
      {compact ? <strong>{title}</strong> : <h1>{title}</h1>}
      <SessionBranch session={selected} working={selectedWorking} />
     </div>
     <div className="session-subtitle">
      <span className="session-project" title={projectRoot}>
       {(projectRoot || 'Project').split('/').filter(Boolean).at(-1)}
      </span>
      <p className="lead-identity">
       Lead <strong>{headerRunner === 'agy' ? 'Antigravity' : headerRunner || 'Runner unavailable'}</strong>
       <span title={headerModel}>{headerModel}</span>
       {headerEffort && (
        <small className="lead-reasoning" title="Reasoning effort">
         {headerEffort}
        </small>
       )}
      </p>
     </div>
    </div>
   </div>
 );
}

function ProjectTools({ w, connected, selectedProject, terminalSummary, terminalDock, setTerminalDock, terminalPosition, openProjectTerminal, tab, inspectorOpen, setInspectorOpen, inspectorTrigger, setTerminalPaste, setSettingsOpen }:
 Pick<SessionHeaderProps, 'w' | 'connected' | 'selectedProject' | 'terminalSummary' | 'terminalDock' | 'setTerminalDock' | 'terminalPosition' | 'openProjectTerminal' | 'tab' | 'inspectorOpen' | 'setInspectorOpen' | 'inspectorTrigger' | 'setTerminalPaste' | 'setSettingsOpen'>) {
 if (!selectedProject) return null;
 const { terminalCount, projectTerminalStatus, projectTerminalStatuses } = terminalSummary;
 const expanded = terminalPosition === 'right' ? inspectorOpen && tab === 'terminal' : terminalDock;
 return (
    <div className="session-local-tools">
     <button
      type="button"
      className="quiet session-terminal-toggle"
      aria-label={`Project terminals · ${terminalCount} open ${terminalCount === 1 ? 'terminal' : 'terminals'}${projectTerminalStatus ? ' · ' + projectTerminalStatus : ''}`}
      title={projectTerminalStatus}
      aria-expanded={expanded}
      aria-controls="session-terminal-dock"
      onClick={(event) => {
       if (terminalPosition === 'right') {
        if (expanded) {
         setTerminalPaste(undefined);
         setInspectorOpen(false);
         setTerminalDock(false);
        } else {
         inspectorTrigger.current = event.currentTarget;
         openProjectTerminal();
        }
        return;
       }
       if (terminalDock) setTerminalPaste(undefined);
       setTerminalDock((open) => !open);
      }}
     >
      <svg
       aria-hidden="true"
       width="18"
       height="18"
       viewBox="0 0 16 16"
       fill="none"
       stroke="currentColor"
       strokeWidth="1.3"
       strokeLinecap="round"
       strokeLinejoin="round"
      >
       <rect x="1.5" y="2.5" width="13" height="11" rx="2" />
       <path d="m4 6 2 2-2 2m4 0h3" />
      </svg>
      <small aria-hidden="true">{terminalCount}</small>
      <TerminalBadges statuses={projectTerminalStatuses} />
     </button>
     <PreviewControl
      key={selectedProject.id}
      projectId={selectedProject.id}
      connected={connected}
      previewRevision={w?.preview_revision}
      onOpenSettings={() => setSettingsOpen(true)}
     />
    </div>
 );
}

function InspectorButtons({ tab, setTab, activeSubagents, inspectorOpen, setInspectorOpen, inspectorTrigger, changedFiles, approvalCount }:
 Pick<SessionHeaderProps, 'tab' | 'setTab' | 'activeSubagents' | 'inspectorOpen' | 'setInspectorOpen' | 'inspectorTrigger' | 'changedFiles'> &
 { approvalCount: number }) {
 const controls = [
  { tab: 'activity', label: 'Activity', title: `${approvalCount} pending approvals`, count: approvalCount,
   icon: <><circle cx="8" cy="8" r="6"/><path d="M8 4v4l3 2"/></> },
  { tab: 'subagents', label: 'Subagents', title: `${activeSubagents} running subagents`, count: activeSubagents,
   icon: <><circle cx="6" cy="5" r="2.5"/><path d="M1 14c0-5 10-5 10 0M11 3c4 0 4 5 0 5M12 10c2 0 3 2 3 4"/></> },
  { tab: 'review', label: 'Review', title: changedFiles === undefined ? 'Changes count unavailable' : `${changedFiles} changed files`,
   count: changedFiles ?? '—', icon: <path d="M3.25 1.75h6l3.5 3.5v9h-9.5z M9.25 1.75v3.5h3.5 M5.25 8h3 M6.75 6.5v3 M5.25 11.5h3"/> },
 ];
 return <div className="inspector-actions" role="group" aria-label="Session inspector">
  {controls.map(control => {
   const expanded = inspectorOpen && tab === control.tab;
   return <button key={control.tab} type="button" className="quiet" aria-label={`Open ${control.label}`}
    title={control.title} aria-expanded={expanded} aria-controls="session-inspector"
    onClick={event => {
     inspectorTrigger.current = event.currentTarget;
     setTab(control.tab);
     setInspectorOpen(!expanded);
    }}>
    <svg aria-hidden="true" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor"
     strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round">{control.icon}</svg>
    <small>{control.count}</small>
   </button>;
  })}
 </div>;
}

export function SessionHeader({
 w,
 connected,
 busy,
 pending,
 selected,
 mode,
 setUpdateSettings,
 updates,
 setTerminalPaste,
 terminalDock,
 setTerminalDock,
 terminalPosition,
 openProjectTerminal,
 setSettingsOpen,
 tab,
 setTab,
 refreshWorkspace,
 activeSubagents,
 inspectorOpen,
 setInspectorOpen,
 inspectorTrigger,
 permissionRows,
 conversation,
 selectedProject,
 terminalSummary,
 receipts,
 changedFiles,
 selectedWorking,
 openSessionDialog,
 opener,
 mobile,
}: SessionHeaderProps) {
 const [details, setDetails] = useState(false);
 const title = conversation?.title || 'Workspace';
 const identity = <SessionIdentity {...{receipts,conversation,selected,selectedWorking}} compact={!!mobile}
  title={title} projectRoot={selectedProject?.root || w?.project}/>;
 const sessionActions = <>
   {conversation && !conversation.contract && (
    <button
     type="button"
     className="quiet"
     disabled={!connected || busy || !!pending}
     onClick={() => { setDetails(false); openSessionDialog('transition'); }}
    >
     Start canonical session
    </button>
   )}
   {mode === 'session_v1' && conversation && (
    <SessionMenu
     key={selected}
     session={conversation}
     connected={connected}
     blocked={busy || !!pending}
     working={selectedWorking}
     inline={!!mobile}
     onAssignments={() => { setDetails(false); openSessionDialog('assignments'); }}
     onChanged={async () => {
      await refreshWorkspace();
     }}
    />
   )}
 </>;
 const openUpdates = () => {
  setDetails(false);
  setUpdateSettings(true);
  setSettingsOpen(true);
 };
 if (mobile) return <header className="app-header mobile-session-header">
  {opener}
  <h1 className="session-title-line">
   <button type="button" className="quiet mobile-session-title" aria-haspopup="dialog" aria-expanded={details}
    aria-label="Session details" aria-description={title} onClick={() => setDetails(true)}>
    <span className="mobile-session-dot" data-connected={connected} data-working={selectedWorking}
     title={selectedWorking ? 'Working' : connected ? 'Connected' : 'Disconnected'} />
    <span>{title}</span>
    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4"><path d="m4 6 4 4 4-4" /></svg>
   </button>
  </h1>
  {details && <MobileSheet title="Session details" onClose={() => setDetails(false)}>
   {identity}
   <div className="mobile-detail-actions">
    <button type="button" className="quiet" onClick={() => { setDetails(false); mobile.switchSession(); }}>Switch session</button>
    <button type="button" className="quiet" onClick={() => { setDetails(false); mobile.openActivity(); }}>
     Activity{permissionRows.length > 0 ? ` · ${permissionRows.length} pending approvals` : ''}
    </button>
    <UpdateIndicator status={updates.status} onOpen={openUpdates} />
   </div>
   {sessionActions}
  </MobileSheet>}
 </header>;
 return (
  <header className="app-header">
   {opener}
   {identity}
   <ProjectTools {...{w,connected,selectedProject,terminalSummary,terminalDock,setTerminalDock,terminalPosition,openProjectTerminal,tab,inspectorOpen,setInspectorOpen,inspectorTrigger,setTerminalPaste,setSettingsOpen}}/>
   <UpdateIndicator status={updates.status} onOpen={openUpdates} />
   <InspectorButtons {...{tab,setTab,activeSubagents,inspectorOpen,setInspectorOpen,inspectorTrigger,changedFiles}}
    approvalCount={permissionRows.length}/>
   {sessionActions}
   {mode === 'session_v1' && (
    <ApprovalChip mode={conversation?.contract?.approvals === 'yolo' ? 'yolo' : 'relay'} />
   )}
  </header>
 );
}
