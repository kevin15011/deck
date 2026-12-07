import { PreviewControl } from './previews';
import { countOpenTerminals, type useTerminalInventory } from './terminal/inventory';
import type { PasteRequest } from './terminal/bridges';
import { UpdateIndicator, useUpdates } from './updates';
import { ApprovalChip } from './session-approvals';
import { SessionMenu } from './session-menu';
import { SessionBranch } from './session-branch';
import React, { useState } from 'react';
import { MobileSheet } from './app-mobile';
import { type Workspace, type Mode, type Receipt } from './api';

export function projectTerminalSummary(items: ReturnType<typeof useTerminalInventory>['items'], projectId?: string) {
 const projectTerminals = items?.filter((item) => item.projectId === projectId);
 const terminalCount = countOpenTerminals(projectTerminals);
 const projectTerminalStatuses = [
  {
   active: projectTerminals?.some((item) => item.waiting),
   state: 'waiting',
   label: 'Waiting for input',
   mark: '!',
  },
  {
   active: projectTerminals?.some((item) => item.exit && item.exit.code !== 0),
   state: 'failure',
   label: 'Terminal exited with an error',
   mark: '×',
  },
  {
   active: projectTerminals?.some((item) => item.exit?.code === 0),
   state: 'success',
   label: 'Terminal exited successfully',
   mark: '✓',
  },
 ].filter((status) => status.active);
 const projectTerminalStatus = projectTerminalStatuses.map((status) => status.label).join(' · ');
 return { terminalCount, projectTerminalStatus, projectTerminalStatuses };
}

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
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 tab: string;
 setTab: React.Dispatch<React.SetStateAction<string>>;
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
 const { terminalCount, projectTerminalStatus, projectTerminalStatuses } = terminalSummary;
 const headerReceipt = receipts.filter((r) => r.model && r.recalled_ms === undefined).at(-1);
 const headerRunner = headerReceipt
  ? headerReceipt.presentation?.recorded_runner
  : conversation?.contract?.members.lead?.runnerId;
 const headerModel = headerReceipt?.model || conversation?.contract?.members.lead?.modelId || 'Model pending';
 const headerEffort = headerReceipt
  ? headerRunner === 'agy'
    ? headerReceipt.configuration?.session_contract?.members.lead?.thinking
    : headerReceipt.presentation?.reasoning?.effort
  : conversation?.contract?.members.lead?.thinking;
 const [details, setDetails] = useState(false);
 const title = conversation?.title || 'Workspace';
 const identity = (
   <div className="session-identity">
    <img className="agent-avatar" src="/avatars/lead.png" width="32" height="32" alt="" />
    <div className="session-identity-text">
     <div className="session-title-line">
      {mobile ? <strong>{title}</strong> : <h1>{title}</h1>}
      <SessionBranch session={selected} />
     </div>
     <div className="session-subtitle">
      <span className="session-project" title={selectedProject?.root || w?.project}>
       {(selectedProject?.root || w?.project || 'Project').split('/').filter(Boolean).at(-1)}
      </span>
      <p className="lead-identity">
       Lead <strong>{headerRunner === 'agy' ? 'Antigravity' : headerRunner || 'Runner unavailable'}</strong>
       {headerModel && <span title={headerModel}>{headerModel}</span>}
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
   {selectedProject && (
    <div className="session-local-tools">
     <button
      type="button"
      className="quiet session-terminal-toggle"
      aria-label={`Project terminals · ${terminalCount} open ${terminalCount === 1 ? 'terminal' : 'terminals'}${projectTerminalStatus ? ' · ' + projectTerminalStatus : ''}`}
      title={projectTerminalStatus}
      aria-expanded={terminalDock}
      aria-controls="session-terminal-dock"
      onClick={() => {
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
      {projectTerminalStatuses.map((status) => (
       <span key={status.state} aria-hidden="true" className="terminal-badge" data-state={status.state}>
        {status.mark}
       </span>
      ))}
     </button>
     <PreviewControl
      key={selectedProject.id}
      projectId={selectedProject.id}
      connected={connected}
      previewRevision={w?.preview_revision}
      onOpenSettings={() => setSettingsOpen(true)}
     />
    </div>
   )}
   <UpdateIndicator status={updates.status} onOpen={openUpdates} />
   <div className="inspector-actions" role="group" aria-label="Session inspector">
    {(['activity', 'subagents', 'review'] as const).map((item, i) => (
     <button
      key={item}
      type="button"
      className="quiet"
      aria-label={`Open ${item === 'review' ? 'Review' : item === 'activity' ? 'Activity' : 'Subagents'}`}
      title={
       item === 'activity'
        ? `${permissionRows.length} pending approvals`
        : item === 'subagents'
          ? `${activeSubagents} running subagents`
          : changedFiles === undefined
            ? 'Changes count unavailable'
            : `${changedFiles} changed files`
      }
      aria-expanded={inspectorOpen && tab === item}
      aria-controls="session-inspector"
      onClick={(e) => {
       inspectorTrigger.current = e.currentTarget;
       setTab(item);
       setInspectorOpen(!(inspectorOpen && tab === item));
      }}
     >
      <svg
       aria-hidden="true"
       width="16"
       height="16"
       viewBox="0 0 16 16"
       fill="none"
       stroke="currentColor"
       strokeWidth="1.25"
       strokeLinecap="round"
       strokeLinejoin="round"
      >
       {i === 0 ? (
        <>
         <circle cx="8" cy="8" r="6" />
         <path d="M8 4v4l3 2" />
        </>
       ) : i === 1 ? (
        <>
         <circle cx="6" cy="5" r="2.5" />
         <path d="M1 14c0-5 10-5 10 0M11 3c4 0 4 5 0 5M12 10c2 0 3 2 3 4" />
        </>
       ) : (
        <>
         <path d="M3.25 1.75h6l3.5 3.5v9h-9.5z M9.25 1.75v3.5h3.5 M5.25 8h3 M6.75 6.5v3 M5.25 11.5h3" />
        </>
       )}
      </svg>
      <small>{[permissionRows.length, activeSubagents, changedFiles ?? '—'][i]}</small>
     </button>
    ))}
   </div>
   {sessionActions}
   {mode === 'session_v1' && (
    <ApprovalChip mode={conversation?.contract?.approvals === 'yolo' ? 'yolo' : 'relay'} />
   )}
  </header>
 );
}
