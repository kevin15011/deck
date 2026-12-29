import { attachComposerFocus } from './composer-focus';
import { acknowledgedDraft } from './command-admission';
import type { DraftStore } from './dictation/composer';
import { useImageRemoval, useImages, type Preview } from './images';
import React, { useRef, useState, useMemo, useCallback } from 'react';
import { load, save, type Workspace, type Receipt, type Mode } from './api';
import { pendingCommands, forgetCommand, matchesCommand, type PendingCommand } from './command-pending';
import type { DecisionSelection } from './decisions';

export function useDraftSelection() {
 const [decisionSelection, setDecisionSelection] = useState<DecisionSelection>();
 const selectionRef = useRef<DecisionSelection | undefined>(undefined),
  submissionSelection = useRef<{ id: string; selection: DecisionSelection | undefined } | undefined>(undefined);
 function selectDecision(value: DecisionSelection | undefined) {
  selectionRef.current = value;
  setDecisionSelection(value);
 }
 return {
  decisionSelection,
  selectionRef,
  submissionSelection,
  selectDecision,
 };
}

type UseComposerDraftStateOptions = {
 setError: React.Dispatch<React.SetStateAction<string>>;
};

export function useComposerDraftState({ setError }: UseComposerDraftStateOptions) {
 const [draft, setDraft] = useState(''),
  [pending, setPending] = useState(''),
  [selected, setSelected] = useState(''),
  [fresh, setFresh] = useState(false);
 const scope = useRef(''),
  selectedRef = useRef('');
 const removeImageMotion = useImageRemoval();
 const images = useImages(setError),
  [preview, setPreview] = useState<Preview>();
 const [legacy, setLegacy] = useState(() => load('draft') || load('unassigned-draft'));
 return {
  draft,
  setDraft,
  pending,
  setPending,
  selected,
  setSelected,
  fresh,
  setFresh,
  scope,
  selectedRef,
  removeImageMotion,
  images,
  preview,
  setPreview,
  legacy,
  setLegacy,
 };
}

export function useComposerMode() {
 const [mode, setMode] = useState<Mode>(() => (load('mode') === 'reviewed_edit' ? 'reviewed_edit' : 'read_only'));
 return {
  mode,
  setMode,
 };
}

export function useComposerElements() {
 const composerDock = useRef<HTMLDivElement>(null),
  permissionDock = useRef<HTMLDivElement>(null),
  conversationFloat = useRef<HTMLDivElement>(null),
  composerWrap = useRef<HTMLDivElement>(null),
  composerInput = useRef<HTMLTextAreaElement>(null);
 const bindComposerInput = useCallback((input: HTMLTextAreaElement | null) => {
  composerInput.current = input;
  if (!input) return;
  const detach = attachComposerFocus(input);
  return () => {
   detach();
   composerInput.current = null;
  };
 }, []);
 return {
  composerDock,
  permissionDock,
  conversationFloat,
  composerWrap,
  composerInput,
  bindComposerInput,
 };
}

type UseComposerStorageOptions = {
 w: Workspace | undefined;
 draft: string;
 setDraft: React.Dispatch<React.SetStateAction<string>>;
 pending: string;
 selected: string;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 volatileDrafts: React.RefObject<Map<string, { text: string; baseline: string }>>;
};

export function useComposerStorage({
 w,
 draft,
 setDraft,
 pending,
 selected,
 scope,
 selectedRef,
 volatileDrafts,
}: UseComposerStorageOptions) {
 const sendFlight = useRef<{ id: string; controller: AbortController; reconciled: boolean } | undefined>(
  undefined,
 );
 const sendError = useRef<{ id: string; message: string } | undefined>(undefined);
 const draftRef = useRef(draft),
  pendingRef = useRef(pending),
  sending = useRef(false);
 draftRef.current = draft;
 pendingRef.current = pending;
 function writeDraft(owner: string, text: string) {
  const transient = volatileDrafts.current.get(owner);
  if (!transient) {
   save(owner + '.draft', text);
   return;
  }
  if (text) {
   volatileDrafts.current.set(owner, { ...transient, text });
   return;
  }
  volatileDrafts.current.delete(owner);
  if (load(owner + '.draft') === transient.baseline) save(owner + '.draft', '');
 }
 const dictationDrafts = useMemo<DraftStore>(() => {
  const owner = scope.current,
   id = selected;
  return {
   get: (session) =>
    session === id ? (scope.current === owner ? draftRef.current : load(owner + '.draft')) : undefined,
   set: (session, text) => {
    if (session !== id || scope.current !== owner || selectedRef.current !== id) return;
    writeDraft(owner, text);
    draftRef.current = text;
    setDraft(text);
   },
  };
 }, [selected, w?.host_id]);
 const scopedKeys = [
  'draft',
  'pending',
  'pending-prompt',
  'pending-mode',
  'pending-fresh',
  'pending-images',
  'pending-target',
  'mode',
  'fresh',
 ];
 const storageKey = (key: string) =>
  scopedKeys.includes(key) ? (scope.current ? scope.current + '.' + key : 'unassigned-' + key) : key;
 const store = (key: string, value: string) => {
  if (key === 'draft' && scope.current) writeDraft(scope.current, value);
  else save(storageKey(key), value);
 };
 return {
  sendFlight,
  sendError,
  draftRef,
  pendingRef,
  sending,
  dictationDrafts,
  store,
 };
}

type PendingInputCallbacksOptions = {
 selectionRef: React.RefObject<DecisionSelection | undefined>;
 submissionSelection: React.RefObject<{ id: string; selection: DecisionSelection | undefined } | undefined>;
 selectDecision: (value: DecisionSelection | undefined) => void;
 setDraft: React.Dispatch<React.SetStateAction<string>>;
 setPending: React.Dispatch<React.SetStateAction<string>>;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 images: ReturnType<typeof useImages>;
 volatileDrafts: React.RefObject<Map<string, { text: string; baseline: string }>>;
 draftRef: React.RefObject<string>;
 pendingRef: React.RefObject<string>;
 onDraftCleared?: () => void;
};

export function pendingInputCallbacks({
 selectionRef,
 submissionSelection,
 selectDecision,
 setDraft,
 setPending,
 scope,
 selectedRef,
 images,
 volatileDrafts,
 draftRef,
 pendingRef,
 onDraftCleared,
}: PendingInputCallbacksOptions) {
 function refreshPending() {
  const p = pendingCommands(localStorage, scope.current, selectedRef.current)[0];
  if (p && p.id !== pendingRef.current && !selectionRef.current) {
   selectDecision(p.target ?? undefined);
   submissionSelection.current = { id: p.id, selection: p.target ?? undefined };
  }
  pendingRef.current = p?.id || '';
  setPending(pendingRef.current);
 }
 function clearPending(p: PendingCommand, owner = scope.current) {
  forgetCommand(localStorage, owner, p);
  if (scope.current === owner) refreshPending();
 }
 function acknowledge(p: PendingCommand, accepted: Receipt, owner = scope.current) {
  if (!matchesCommand(p, accepted))
   throw new Error('Recorded command differs from the retained input snapshot. Identity and draft preserved.');
  // The workspace stream may already have settled this submission. Later recall/edit state
  // has a new owner even when its text and attachment IDs are identical.
  if (
   !pendingCommands(localStorage, owner, p.session).some((saved) => JSON.stringify(saved) === JSON.stringify(p))
  )
   return;
  const positions = images.consume(owner, p.attachments);
  const durableDraft = load(owner + '.draft');
  const volatileDraft = volatileDrafts.current.get(owner);
  const submittedDraft = volatileDraft?.text ?? durableDraft;
  const remaining = acknowledgedDraft(
   p,
   scope.current === owner ? draftRef.current : submittedDraft,
   submittedDraft,
   positions,
  );
  if (remaining !== undefined) {
   if (!volatileDraft || durableDraft === volatileDraft.baseline) {
    save(owner + '.draft', remaining);
    volatileDrafts.current.delete(owner);
   } else if (remaining) {
    volatileDrafts.current.set(owner, { ...volatileDraft, text: remaining });
   } else volatileDrafts.current.delete(owner);
   if (scope.current === owner) {
    draftRef.current = remaining;
    setDraft(remaining);
   }
  }
  if (scope.current !== owner) {
   clearPending(p, owner);
   return;
  }
  const binding = submissionSelection.current;
  if (binding?.id === p.id && selectionRef.current === binding.selection) selectDecision(undefined);
  clearPending(p);
  if (remaining === '') onDraftCleared?.();
 }
 return {
  refreshPending,
  clearPending,
  acknowledge,
 };
}
