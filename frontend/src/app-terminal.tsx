import { useTerminalInventory } from './terminal/inventory';
import { terminalDraft, type PasteRequest } from './terminal/bridges';
import type { Navigation } from './sidebar';
import { useOriginalHistory } from './history';
import { PaneDivider, defaultTerminalHeight } from './pane-divider';
import type { ContentMode } from './preferences';
import React, { useEffect, useRef, useState, useCallback } from 'react';
import { request, load, type Workspace } from './api';

const TerminalView = React.lazy(() => import('./terminal/terminal-view'));

export function useTerminalDockState() {
 const [globalTerminals, setGlobalTerminals] = useState(
  () => new URL(location.href).searchParams.get('terminals') === '1',
 );
 const [terminalPaste, setTerminalPaste] = useState<PasteRequest & { session: string }>();
 const terminalPasteId = useRef(0);
 const [terminalSelections, setTerminalSelections] = useState<Record<string, string | undefined>>({});
 const [terminalDock, setTerminalDock] = useState(false),
  [terminalHeight, setTerminalHeight] = useState(defaultTerminalHeight);
 return {
  globalTerminals,
  setGlobalTerminals,
  terminalPaste,
  setTerminalPaste,
  terminalPasteId,
  terminalSelections,
  setTerminalSelections,
  terminalDock,
  setTerminalDock,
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
 setTerminalPaste: React.Dispatch<React.SetStateAction<(PasteRequest & { session: string }) | undefined>>;
 terminalPasteId: React.RefObject<number>;
 volatileDrafts: React.RefObject<Map<string, { text: string; baseline: string }>>;
 setTerminalDock: React.Dispatch<React.SetStateAction<boolean>>;
 setTab: React.Dispatch<React.SetStateAction<string>>;
 contentMode: ContentMode;
 setContentMode: React.Dispatch<React.SetStateAction<ContentMode>>;
 composerInput: React.RefObject<HTMLTextAreaElement | null>;
 draftRef: React.RefObject<string>;
 narrow: boolean;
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
 setTerminalPaste,
 terminalPasteId,
 volatileDrafts,
 setTerminalDock,
 setTab,
 contentMode,
 setContentMode,
 composerInput,
 draftRef,
 narrow,
}: UseTerminalBridgeOptions) {
 const terminalProject = w?.sessions.find((session) => session.id === selected)?.project;
 const terminalInventory = useTerminalInventory(connected, w?.host_id);
 const terminalScope = globalTerminals ? '*' : terminalProject?.id;
 useEffect(() => {
  if (globalTerminals || original.selection) setTerminalPaste(undefined);
 }, [globalTerminals, original.selection]);
 const runSnippet = useCallback((snippet: string) => {
  setTerminalPaste({ id: ++terminalPasteId.current, snippet, session: selectedRef.current });
  setTerminalDock(true);
 }, []);
 function copyTerminalOutput(output: string) {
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
  if (narrow) setTab('conversation');
  else if (contentMode === 'workspace') setContentMode('both');
  requestAnimationFrame(() => {
   if (scope.current === owner) composerInput.current?.focus({ preventScroll: true });
  });
 }
 return {
  terminalInventory,
  terminalScope,
  runSnippet,
  copyTerminalOutput,
 };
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
 terminalPaste: (PasteRequest & { session: string }) | undefined;
 setTerminalPaste: React.Dispatch<React.SetStateAction<(PasteRequest & { session: string }) | undefined>>;
 terminalSelections: Record<string, string | undefined>;
 setTerminalSelections: React.Dispatch<React.SetStateAction<Record<string, string | undefined>>>;
 mobile?: { active: boolean };
 terminalHeight: number;
 setTerminalHeight: React.Dispatch<React.SetStateAction<number>>;
 terminalInventory: ReturnType<typeof useTerminalInventory>;
 copyTerminalOutput: (output: string) => void;
 selectedProject: NonNullable<Workspace['sessions'][number]['project']>;
};

export function SessionTerminalDock({
 selected,
 terminalPaste,
 setTerminalPaste,
 terminalSelections,
 setTerminalSelections,
 terminalHeight,
 mobile,
 setTerminalHeight,
 terminalInventory,
 copyTerminalOutput,
 selectedProject,
}: SessionTerminalDockProps) {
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
