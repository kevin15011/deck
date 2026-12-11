import { countOpenTerminals, useTerminalInventory } from './terminal/inventory';
import { terminalDraft, type PasteRequest } from './terminal/bridges';
import type { Navigation } from './sidebar';
import type { useOriginalHistory } from './history';
import { PaneDivider, defaultTerminalHeight } from './pane-divider';
import React, { useEffect, useRef, useState } from 'react';
import { load, type Workspace } from './api';

const TerminalView = React.lazy(() => import('./terminal/terminal-view'));

export function useProjectTerminalState() {
 const [terminalPaste, setTerminalPaste] = useState<PasteRequest & { session: string }>();
 const terminalPasteId = useRef(0);
 const [terminalSelections, setTerminalSelections] = useState<Record<string, string | undefined>>({});
 const [terminalHeight, setTerminalHeight] = useState(defaultTerminalHeight);
 return {
  terminalPaste,
  setTerminalPaste,
  terminalPasteId,
  terminalSelections,
  setTerminalSelections,
  terminalHeight,
  setTerminalHeight,
 };
}

type UseTerminalBridgeOptions = {
 w: Workspace | undefined;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 original: ReturnType<typeof useOriginalHistory>;
 setDraft: React.Dispatch<React.SetStateAction<string>>;
 selected: string;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 globalTerminals: boolean;
 projectId: string | undefined;
 setTerminalPaste: React.Dispatch<React.SetStateAction<(PasteRequest & { session: string }) | undefined>>;
 terminalPasteId: React.RefObject<number>;
 volatileDrafts: React.RefObject<Map<string, { text: string; baseline: string }>>;
 openProjectTerminal: () => void;
 returnToMobileChat: () => void;
 revealComposer: () => void;
 composerInput: React.RefObject<HTMLTextAreaElement | null>;
 draftRef: React.RefObject<string>;
};

export function useTerminalBridge({
 w,
 setError,
 connected,
 original,
 setDraft,
 selected,
 scope,
 selectedRef,
 globalTerminals,
 projectId,
 setTerminalPaste,
 terminalPasteId,
 volatileDrafts,
 openProjectTerminal,
 returnToMobileChat,
 revealComposer,
 composerInput,
 draftRef,
}: UseTerminalBridgeOptions) {
 const terminalInventory = useTerminalInventory(connected, w?.host_id);
 const terminalScope = globalTerminals ? '*' : projectId;
 useEffect(() => {
  if (globalTerminals || original.selection) setTerminalPaste(undefined);
 }, [globalTerminals, original.selection]);
 function runSnippet(snippet: string) {
  openProjectTerminal();
  setTerminalPaste({ id: ++terminalPasteId.current, snippet, session: selectedRef.current });
 }
 function copyTerminalOutput(output: string) {
  returnToMobileChat();
  const owner = scope.current;
  if (!owner || selectedRef.current !== selected) return;
  const next = terminalDraft(draftRef.current, output);
  if (next === undefined) {
   setError('There is no space left in this draft for terminal output.');
   return;
  }
  const baseline = volatileDrafts.current.get(owner)?.baseline ?? load(owner + '.draft');
  volatileDrafts.current.set(owner, { text: next, baseline });
  draftRef.current = next;
  setDraft(next);
  revealComposer();
  requestAnimationFrame(() => {
   if (scope.current === owner) composerInput.current?.focus({ preventScroll: true });
  });
 }
 return {
  terminalInventory,
  terminalScope,
  terminalSummary: projectTerminalSummary(terminalInventory.items, projectId),
  runSnippet,
  copyTerminalOutput,
 };
}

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

export function TerminalBadges({ statuses }: {
 statuses: ReturnType<typeof projectTerminalSummary>['projectTerminalStatuses'];
}) {
 return statuses.map(({ state, mark }) => (
  <span key={state} aria-hidden="true" className="terminal-badge" data-state={state}>{mark}</span>
 ));
}

type HostTerminalsProps = {
 mobile: boolean;
 sidebarMeta: Navigation;
 w: Workspace | undefined;
 opener: React.ReactNode;
 terminalInventory: ReturnType<typeof useTerminalInventory>;
};

export function HostTerminals({ sidebarMeta, w, opener, terminalInventory, mobile }: HostTerminalsProps) {
 return (
  <div id="host-terminals" className="app-body">
   <header className="app-header">
    {opener}
    <h1>Terminals</h1>
   </header>
   <React.Suspense
    fallback={
     <p className="terminal-notice" role="status">
      Opening terminals…
     </p>
    }
   >
    <TerminalView
     inventory={terminalInventory}
     mobile={mobile ? {active: true} : undefined}
     projects={
      new Map(w?.projects?.map((project) => [project.id, sidebarMeta.projects[project.id]?.title ?? project.root]))
     }
    />
   </React.Suspense>
  </div>
 );
}

type SessionTerminalDockProps = {
 selected: string;
 dock: ReturnType<typeof useProjectTerminalState>;
 mobile?: { active: boolean };
 terminalInventory: ReturnType<typeof useTerminalInventory>;
 copyTerminalOutput: (output: string) => void;
 selectedProject: Workspace['sessions'][number]['project'];
 open: boolean;
};

export function SessionTerminalDock({
 selected,
 dock,
 mobile,
 terminalInventory,
 copyTerminalOutput,
 selectedProject,
 open,
}: SessionTerminalDockProps) {
 if (!open || !selectedProject) return null;
 const { terminalPaste, setTerminalPaste, terminalSelections, setTerminalSelections, terminalHeight, setTerminalHeight } = dock;
 return (
  <>
   {!mobile && <PaneDivider horizontal hidden={false} value={terminalHeight} onChange={setTerminalHeight} />}
   <div id="session-terminal-dock" className="terminal-dock" hidden={!!mobile && !mobile.active} style={mobile ? undefined : { height: terminalHeight + '%' }}>
    <React.Suspense
     fallback={
      <p className="terminal-notice" role="status">
       Opening terminals…
      </p>
     }
    >
     <TerminalView
      key={selectedProject.id}
      project={selectedProject}
      inventory={terminalInventory}
      mobile={mobile}
      selection={{
       id: terminalSelections[selectedProject.id],
       set: (id) => setTerminalSelections((current) => ({ ...current, [selectedProject.id]: id })),
      }}
      pasteRequest={terminalPaste?.session === selected ? terminalPaste : undefined}
      onPasteHandled={(id) => setTerminalPaste((request) => (request?.id === id ? undefined : request))}
      onOutput={copyTerminalOutput}
     />
    </React.Suspense>
   </div>
  </>
 );
}
