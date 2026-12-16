import type { PasteRequest } from './terminal/bridges';
import { useOriginalHistory } from './history';
import { useSessionLinks } from './use-session-links';
import { canLeaveReview } from './review-panel/edit-navigation';
import { useConversationReview } from './use-conversation-review';
import { useImages, type Preview } from './images';
import React, { useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
 API,
 active,
 receipt,
 request,
 setProjectContext,
 load,
 save,
 sessionStorageScope,
 type Workspace,
 type Receipt,
 type Mode,
} from './api';
import { pendingCommands } from './command-pending';
import type { DecisionSelection } from './decisions';

export function useSelectedConversation(w: Workspace | undefined, selected: string) {
 const conversation = w?.sessions.find(session => session.id === selected);
 const receipts = useMemo(() => w?.receipts.filter(receipt => receipt.session === selected) ?? [], [w, selected]);
 const memberDecisions = useMemo(() => receipts.flatMap(receipt => receipt.decisions), [receipts]);
 return {
  conversation,
  selectedProject: conversation?.project,
  retainedHistory: !!(conversation?.original || conversation?.imported_history),
  claudeLead: conversation?.contract?.members.lead?.runnerId === 'claude',
  receipts,
  memberDecisions,
 };
}

type UseSessionSwitchStateOptions = {
 w: Workspace | undefined;
};

export function useSessionSwitchState({ w }: UseSessionSwitchStateOptions) {
 const selectionEpoch = useRef(0);
 const [openingSession, setOpeningSession] = useState<{ id: string; name: string; error?: string }>();
 const sessionSwitch = useRef<{ id: string; frame: number } | undefined>(undefined);
 const latestWorkspace = useRef(w);
 useLayoutEffect(() => {
  latestWorkspace.current = w;
 }, [w]);
 useLayoutEffect(
  () => () => {
   if (sessionSwitch.current) cancelAnimationFrame(sessionSwitch.current.frame);
  },
  [],
 );
 return {
  openingSession,
  setOpeningSession,
  selectionEpoch,
  sessionSwitch,
  latestWorkspace,
 };
}

type SessionNavigationOptions = {
 submissionSelection: React.RefObject<{ id: string; selection: DecisionSelection | undefined } | undefined>;
 selectDecision: (value: DecisionSelection | undefined) => void;
 w: Workspace | undefined;
 openingSession: { id: string; name: string; error?: string } | undefined;
 setOpeningSession: React.Dispatch<React.SetStateAction<{ id: string; name: string; error?: string } | undefined>>;
 sessionSwitch: React.RefObject<{ id: string; frame: number } | undefined>;
 latestWorkspace: React.RefObject<Workspace | undefined>;
 original: ReturnType<typeof useOriginalHistory>;
 setDraft: React.Dispatch<React.SetStateAction<string>>;
 setPending: React.Dispatch<React.SetStateAction<string>>;
 setSelected: React.Dispatch<React.SetStateAction<string>>;
 setFresh: React.Dispatch<React.SetStateAction<boolean>>;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 images: ReturnType<typeof useImages>;
 setPreview: React.Dispatch<React.SetStateAction<Preview | undefined>>;
 setMode: React.Dispatch<React.SetStateAction<Mode>>;
 setGlobalTerminals: React.Dispatch<React.SetStateAction<boolean>>;
 setTerminalPaste: React.Dispatch<React.SetStateAction<(PasteRequest & { session: string }) | undefined>>;
 volatileDrafts: React.RefObject<Map<string, { text: string; baseline: string }>>;
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
 draftRef: React.RefObject<string>;
 pendingRef: React.RefObject<string>;
 sending: React.RefObject<boolean>;
 following: React.RefObject<boolean>;
 selectionEpoch: React.RefObject<number>;
};

export function createSessionNavigation({
 submissionSelection,
 selectDecision,
 w,
 openingSession,
 setOpeningSession,
 sessionSwitch,
 latestWorkspace,
 original,
 setDraft,
 setPending,
 setSelected,
 setFresh,
 scope,
 selectedRef,
 images,
 setPreview,
 setMode,
 setGlobalTerminals,
 setTerminalPaste,
 volatileDrafts,
 setSettingsOpen,
 setNav,
 draftRef,
 pendingRef,
 sending,
 following,
 selectionEpoch,
}: SessionNavigationOptions) {
 function cancelSessionSwitch() {
  if (sessionSwitch.current) cancelAnimationFrame(sessionSwitch.current.frame);
  sessionSwitch.current = undefined;
  setOpeningSession(undefined);
 }
 function choose(next: Workspace, id: string, preserveHistory = false) {
  const target = next.sessions.find((s) => s.id === id);
  if (!target || sending.current) return false;
  const changingSession = selectedRef.current !== id && next.sessions.some((s) => s.id === selectedRef.current);
  if (changingSession && !canLeaveReview()) {
   cancelSessionSwitch();
   return false;
  }

  const owner = sessionStorageScope(next, target);
  // Read the saved input before changing route ownership. A bad saved receipt
  // must leave the previous conversation intact and available on cancellation.
  const retained = pendingCommands(localStorage, owner, id)[0];
  const draft = volatileDrafts.current.get(owner)?.text ?? load(owner + '.draft'),
   mode = load(owner + '.mode'),
   fresh = load(owner + '.fresh');
  save(`host.${next.host_id}.selected`, id);
  if (!preserveHistory) {
   original.select(undefined);
   const url = new URL(location.href);
   if (url.searchParams.get('session') !== id) url.searchParams.delete('reply');
   url.searchParams.set('session', id);
   history.replaceState(null, '', url.pathname + url.search);
  }
  cancelSessionSwitch();
  selectionEpoch.current++;
  scope.current = owner;
  if (selectedRef.current !== id) setTerminalPaste(undefined);
  selectedRef.current = id;
  setSelected(id);
  setProjectContext(target.project?.id ?? '');
  images.restore(owner, id);
  setPreview(undefined);
  setDraft(draft);
  draftRef.current = draft;
  pendingRef.current = retained?.id || '';
  setPending(pendingRef.current);
  selectDecision(retained?.target ?? undefined);
  submissionSelection.current = retained
   ? { id: retained.id, selection: retained.target ?? undefined }
   : undefined;
  if (target.contract) {
   setMode('session_v1');
   setFresh(false);
  } else {
   setMode(
    mode === 'ordinary_read_only_v1' ||
     mode === 'ordinary_reviewed_v1' ||
     mode === 'developer' ||
     mode === 'team' ||
     mode === 'reviewed_edit'
     ? mode
     : 'read_only',
   );
   setFresh(fresh === 'true');
  }
  following.current = true;
  return true;
 }
 function selectLiveSession(id: string) {
  const target = w?.sessions.find((s) => s.id === id);
  setGlobalTerminals(false);
  setSettingsOpen(false);
  setNav(false);
  if (!w || sending.current || sessionSwitch.current?.id === id) return;
  if (!target) {
   if (openingSession?.id === id)
    setOpeningSession({ ...openingSession, error: 'This conversation is no longer available.' });
   return;
  }
  cancelSessionSwitch();
  const epoch = ++selectionEpoch.current;
  const wasHistorical = !!original.selection;
  original.select(undefined);
  if (selectedRef.current === id && !wasHistorical) return;

  const opening = { id, name: target.title };
  function open(next: Workspace | undefined) {
   if (selectionEpoch.current !== epoch || sending.current) {
    cancelSessionSwitch();
    return;
   }
   try {
    if (!next?.sessions.some((session) => session.id === id)) throw Error('This conversation is no longer available.');
    choose(next, id);
   } catch (e) {
    sessionSwitch.current = undefined;
    setOpeningSession({ ...opening, error: e instanceof Error ? e.message : String(e) });
   }
  }

  const rowBudget = 24,
   characterBudget = 16_384;
  let rows = 0,
   characters = 0;
  for (const receipt of w.receipts) {
   if (receipt.session !== id || receipt.phase === 'queued' || receipt.recalled_ms !== undefined) continue;
   rows++;
   characters += receipt.prompt.length + receipt.text.length;
   if (rows >= rowBudget || characters >= characterBudget) break;
  }
  if (rows < rowBudget && characters < characterBudget) {
   open(w);
   return;
  }

  // Let the browser paint the requested route's loader before opening it.
  setOpeningSession(opening);
  const pending = {
   id,
   frame: requestAnimationFrame(() => {
    pending.frame = requestAnimationFrame(() => {
     if (sessionSwitch.current === pending) open(latestWorkspace.current);
    });
   }),
  };
  sessionSwitch.current = pending;
 }
 return {
  cancelSessionSwitch,
  choose,
  selectLiveSession,
 };
}

type SessionAvailabilityOptions = {
 w: Workspace | undefined;
 connected: boolean;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 settingsOpen: boolean;
 tab: string;
 denied: React.RefObject<boolean>;
 receipts: Receipt[];
 inspectorOpen: boolean;
 conversation: Workspace['sessions'][number] | undefined;
 selectedProject: Workspace['sessions'][number]['project'];
};

export function useSessionAvailability({
 w,
 connected,
 original,
 selected,
 settingsOpen,
 tab,
 denied,
 receipts,
 inspectorOpen,
 conversation,
 selectedProject,
}: SessionAvailabilityOptions) {
 const currentFolder = w?.projects?.find((p) => p.id === selectedProject?.id);
 const replacementProject =
  currentFolder && selectedProject && currentFolder.identity !== selectedProject.identity ? currentFolder : undefined;
 const previousFolder = !!replacementProject;
 const reviewVisible = !settingsOpen && !original.selection && tab === 'review' && inspectorOpen;
 const { reviewScope, reviewStore, changedFiles, reviewLoaded } = useConversationReview({
  w,
  conversation,
  selectedProject,
  selected,
  previousFolder,
  denied: denied.current,
  connected,
  reviewVisible,
 });
 const selectedAvailability = previousFolder
  ? 'This conversation is saved with the previous copy of this folder.'
  : conversation?.contract && w?.session_availability && Object.hasOwn(w.session_availability, conversation.id)
    ? w.session_availability[conversation.id]
    : selectedProject && w?.project_availability
      ? Object.hasOwn(w.project_availability, selectedProject.id)
        ? w.project_availability[selectedProject.id]
        : 'Project availability is unavailable.'
      : w?.availability;
 const selectedTeamAvailability =
  selectedProject && w?.project_team_availability
   ? Object.hasOwn(w.project_team_availability, selectedProject.id)
     ? w.project_team_availability[selectedProject.id]
     : 'Investigator is not prepared for this project.'
   : w?.team_availability;
 const projectTrusted = selectedProject
  ? (w?.project_trust?.[selectedProject.id] ?? false)
  : (w?.trusted ?? false);
 const working =
  !!w &&
  (w.process_active ||
   w.receipts.some(active) ||
   w.tasks.some((t) => t.attempts.some((a) => active(a as unknown as Receipt) || a.phase === 'uncertain')));
 const selectedWorking = receipts.some(active);
 return {
  availabilityNotice: {
   message: conversation && selectedAvailability,
   replacementProject,
  },
  previousFolder,
  reviewVisible,
  reviewScope,
  reviewStore,
  changedFiles,
  reviewLoaded,
  selectedAvailability,
  selectedTeamAvailability,
  projectTrusted,
  working,
  selectedWorking,
 };
}

type SessionActionsOptions = {
 w: Workspace | undefined;
 setW: React.Dispatch<React.SetStateAction<Workspace | undefined>>;
 setError: React.Dispatch<React.SetStateAction<string>>;
 busy: boolean;
 selected: string;
 selectedRef: React.RefObject<string>;
 setCreationProject: React.Dispatch<React.SetStateAction<string>>;
 setSessionDialog: React.Dispatch<React.SetStateAction<'new' | 'assignments' | 'transition' | null>>;
 trustBusy: boolean;
 setTrustBusy: React.Dispatch<React.SetStateAction<boolean>>;
 setGlobalTerminals: React.Dispatch<React.SetStateAction<boolean>>;
 setTab: React.Dispatch<React.SetStateAction<string>>;
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
 refreshWorkspace: () => Promise<Workspace>;
 store: (key: string, value: string) => void;
 choose: (next: Workspace, id: string, preserveHistory?: boolean) => boolean;
 selectedProject: Workspace['sessions'][number]['project'];
 projectTrusted: boolean;
 selectionEpoch: React.RefObject<number>;
 clearPendingNavigation: () => void;
};

export function createSessionActions({
 w,
 setW,
 setError,
 busy,
 selected,
 selectedRef,
 setCreationProject,
 setSessionDialog,
 trustBusy,
 setTrustBusy,
 setGlobalTerminals,
 setTab,
 setNav,
 refreshWorkspace,
 store,
 choose,
 selectedProject,
 projectTrusted,
 selectionEpoch,
 clearPendingNavigation,
}: SessionActionsOptions) {
 async function trust(trusted: boolean) {
  if (!w || trustBusy) return;
  const previous = projectTrusted;
  setTrustBusy(true);
  setW((v) =>
   v ? { ...v, trusted, project_trust: { ...v.project_trust, [selectedProject?.id ?? '']: trusted } } : v,
  );
  try {
   await request('POST', '/api/project/trust', { api: API, project: selectedProject?.root ?? w.project, trusted });
  } catch (e) {
   setW((v) =>
    v
     ? { ...v, trusted: previous, project_trust: { ...v.project_trust, [selectedProject?.id ?? '']: previous } }
     : v,
   );
   setError((e as Error).message);
  } finally {
   setTrustBusy(false);
  }
 }
 function openSessionDialog(value: 'new' | 'assignments' | 'transition') {
  selectionEpoch.current++;
  clearPendingNavigation();
  setSessionDialog(value);
 }
 async function sidebarChanged() {
  await refreshWorkspace();
 }
 async function createConversation(projectId = selectedProject?.id) {
  if (w && !busy) {
   setCreationProject(projectId ?? w.projects?.[0]?.id ?? '');
   openSessionDialog('new');
  }
 }
 async function sessionSaved(id: string) {
  try {
   const next = await refreshWorkspace();
   if (selectedRef.current !== id) choose(next, id);
   setGlobalTerminals(false);
   setNav(false);
  } catch (e) {
   setError(String(e));
  }
 }
 async function sessionAction(action: 'release' | 'remove') {
  if (!w || !selected) return;
  if (
   action === 'remove' &&
   (!confirm('Remove this settled conversation from local Deck history? Project files and native history are kept.') ||
    !canLeaveReview())
  )
   return;
  try {
   await request('POST', `/api/sessions/${encodeURIComponent(selected)}/${action}`, { api: API });
   const next = await refreshWorkspace();
   if (action === 'remove') choose(next, next.session);
  } catch (e) {
   setError(String(e));
  }
 }
 async function queueControl(paused: boolean) {
  try {
   await request('POST', '/api/queue', { api: API, paused });
  } catch (e) {
   setError(String(e));
  }
 }
 function changeTab(value: string) {
  setTab(value);
  try {
   store('panel', value);
  } catch (e) {
   setError(String(e));
  }
 }
 return {
  trust,
  openSessionDialog,
  sidebarChanged,
  createConversation,
  sessionSaved,
  sessionAction,
  queueControl,
  changeTab,
 };
}

type HistoryNavigationOptions = {
 w: Workspace | undefined;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 setGlobalTerminals: React.Dispatch<React.SetStateAction<boolean>>;
 settingsOpen: boolean;
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 nav: boolean;
 setNav: React.Dispatch<React.SetStateAction<boolean>>;
 revealComposer: () => void;
 refreshWorkspace: () => Promise<Workspace>;
 sending: React.RefObject<boolean>;
 cancelSessionSwitch: () => void;
 choose: (next: Workspace, id: string, preserveHistory?: boolean) => boolean;
 selectionEpoch: React.RefObject<number>;
};

export function useHistoryNavigation({
 w,
 setError,
 connected,
 original,
 selected,
 sessionDialog,
 setGlobalTerminals,
 settingsOpen,
 setSettingsOpen,
 nav,
 setNav,
 revealComposer,
 refreshWorkspace,
 sending,
 cancelSessionSwitch,
 choose,
 selectionEpoch,
}: HistoryNavigationOptions) {
 const [continuationIssue, setContinuationIssue] = useState('');
 async function selectHistory(value: { project: string; session: string }, leadRunner?: string) {
  setGlobalTerminals(false);
  cancelSessionSwitch();
  const epoch = ++selectionEpoch.current;
  original.select(value);
  const url = new URL(location.href);
  if (url.searchParams.get('session') !== value.session) url.searchParams.delete('reply');
  url.searchParams.set('session', value.session);
  history.replaceState(null, '', url.pathname + url.search);
  setContinuationIssue('');
  setSettingsOpen(false);
  setNav(false);
  const summary = original.pages[value.project]?.sessions.find((s) => s.sessionId === value.session);
  if (
   original.adopted &&
   w &&
   original.projects.some((p) => p.projectId === value.project) &&
   (leadRunner ?? summary?.members.lead?.runnerId) === 'codex'
  ) {
   try {
    await request('POST', `/api/history/sessions/${encodeURIComponent(value.session)}/activate`, {});
    const next = await refreshWorkspace();
    if (selectionEpoch.current !== epoch) return;
    choose(next, value.session);
   } catch (e) {
    if (selectionEpoch.current === epoch) setContinuationIssue(String(e));
   }
  }
 }
 const clearPendingNavigation = useSessionLinks({
  connected, w, original, selected, selectionEpoch, sending, sessionDialog, settingsOpen, nav,
  choose, selectHistory, setError, setGlobalTerminals, setSettingsOpen, setNav, revealComposer,
 });
 return {
  selectHistory,
  continuationIssue,
  clearPendingNavigation,
 };
}
