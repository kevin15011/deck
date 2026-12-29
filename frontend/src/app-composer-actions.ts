import { messageByteLimit, messageBytes } from './message-size';
import { useOriginalHistory } from './history';
import { useLiveSteering } from './live-steering';
import { admitCommand } from './command-admission';
import { useComposerKeyboard } from './composer-keyboard';
import { escapeInput, restoreInput, reconcileRecalls } from './input-recall';
import { useImages, imageLimitProblem, type Preview } from './images';
import React, { useEffect, useRef, useState } from 'react';
import {
 API,
 active,
 receipt,
 request,
 HttpError,
 commandNotAccepted,
 type Workspace,
 type Receipt,
 type Mode,
} from './api';
import { pendingCommands, type PendingCommand } from './command-pending';
import {
 beginCommandTiming,
 markCommandRequest,
 markCommandHeaders,
 observeCommandReceipt,
} from './command-timing';
import type { DecisionSelection } from './decisions';
import { useDisclosureMotion } from './view-motion';

type UseComposerActionsOptions = {
 selectionRef: React.RefObject<DecisionSelection | undefined>;
 submissionSelection: React.RefObject<{ id: string; selection: DecisionSelection | undefined } | undefined>;
 w: Workspace | undefined;
 setW: React.Dispatch<React.SetStateAction<Workspace | undefined>>;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 setConnected: React.Dispatch<React.SetStateAction<boolean>>;
 busy: boolean;
 setBusy: React.Dispatch<React.SetStateAction<boolean>>;
 original: ReturnType<typeof useOriginalHistory>;
 draft: string;
 setDraft: React.Dispatch<React.SetStateAction<string>>;
 pending: string;
 setPending: React.Dispatch<React.SetStateAction<string>>;
 selected: string;
 fresh: boolean;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 images: ReturnType<typeof useImages>;
 preview: Preview | undefined;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 trustBusy: boolean;
 mode: Mode;
 volatileDrafts: React.RefObject<Map<string, { text: string; baseline: string }>>;
 settingsOpen: boolean;
 nav: boolean;
 composerInput: React.RefObject<HTMLTextAreaElement | null>;
 sendFlight: React.RefObject<{ id: string; controller: AbortController; reconciled: boolean } | undefined>;
 sendError: React.RefObject<{ id: string; message: string } | undefined>;
 draftRef: React.RefObject<string>;
 pendingRef: React.RefObject<string>;
 sending: React.RefObject<boolean>;
 denied: React.RefObject<boolean>;
 following: React.RefObject<boolean>;
 refreshPending: () => void;
 clearPending: (p: PendingCommand, owner?: string) => void;
 acknowledge: (p: PendingCommand, accepted: Receipt, owner?: string) => void;
 receipts: Receipt[];
 captureSendMotion: (id: string, session: string, button: HTMLElement | null | undefined) => void;
 inspectorOpen: boolean;
 selectedAvailability: string | null | undefined;
 selectedTeamAvailability: string | null | undefined;
 projectTrusted: boolean;
 working: boolean;
 selectionEpoch: React.RefObject<number>;
};

export function useComposerActions({
 selectionRef,
 submissionSelection,
 w,
 setW,
 setError,
 connected,
 setConnected,
 busy,
 setBusy,
 original,
 draft,
 setDraft,
 pending,
 setPending,
 selected,
 fresh,
 scope,
 selectedRef,
 images,
 preview,
 sessionDialog,
 trustBusy,
 mode,
 volatileDrafts,
 settingsOpen,
 nav,
 composerInput,
 sendFlight,
 sendError,
 draftRef,
 pendingRef,
 sending,
 denied,
 following,
 refreshPending,
 clearPending,
 acknowledge,
 receipts,
 captureSendMotion,
 inspectorOpen,
 selectedAvailability,
 selectedTeamAvailability,
 projectTrusted,
 working,
 selectionEpoch,
}: UseComposerActionsOptions) {
 const liveTarget =
  mode === 'session_v1'
   ? receipts.find((r) => r.can_steer && r.phase === 'running' && !r.cancel_requested && r.thread && r.turn)
   : undefined;
 const live = useLiveSteering(scope.current, receipts);
 const stopTarget = receipts.find(active);
 const [stopRequest, setStopRequest] = useState<{ id: string; session: string; pending: boolean }>();
 const recalling = useRef<{ session: string; restore: boolean } | undefined>(undefined),
  recalled = useRef(new Set<string>());
 const [recoveringDraft, setRecoveringDraft] = useState<string>();
 const stoppingHere = stopRequest?.session === selected && (!stopTarget || stopTarget.id === stopRequest.id);
 const stopping = stoppingHere || stopTarget?.phase === 'cancelling';
 useEffect(() => {
  if (stopRequest && !stopRequest.pending && !w?.receipts.some((r) => r.id === stopRequest.id && active(r)))
   setStopRequest(undefined);
 }, [stopRequest, w?.receipts]);
 const blocked =
  !!original.selection ||
  trustBusy ||
  !connected ||
  !w ||
  !selected ||
  !!selectedAvailability ||
  (mode === 'team' && !!selectedTeamAvailability);
 const imageDrafts = images.drafts[scope.current] || [];
 const attachmentIds = imageDrafts.flatMap((v) => (v.attachment ? [v.attachment.id] : []));
 const incompleteImages = !!imageLimitProblem(imageDrafts) || imageDrafts.some((v) => v.status !== 'ready');
 const stopMode = (!!stopTarget || stoppingHere) && !pending && !draft.trim() && !imageDrafts.length;
 const queuedSend =
  working ||
  stoppingHere ||
  receipts.some((r) => r.phase === 'queued') ||
  (mode !== 'session_v1' && !!w?.queue_paused);
 const sendBlocked =
  blocked ||
  busy ||
  recoveringDraft === selected ||
  ((mode === 'reviewed_edit' || mode === 'developer' || mode === 'ordinary_reviewed_v1') && !projectTrusted);
 const composerLabel = stopMode
  ? stopping
    ? 'Stopping Lead'
    : 'Stop Lead'
  : pending
    ? 'Retry retained message'
    : queuedSend
      ? 'Queue message'
      : 'Send question';
 const composerTitle = !connected
  ? 'Disconnected. Reconnect to ' + (stopMode ? 'stop the Lead' : 'send') + '. Your draft is kept.'
  : stopMode
    ? stopping
      ? 'Waiting for the Lead turn to stop.'
      : 'Stop the current Lead turn. Your draft and queued messages are kept.'
    : blocked
      ? 'Lead is unavailable. Your draft is kept.'
      : pending
        ? 'Retry the exact retained message. Newer draft edits are kept.'
        : queuedSend
          ? 'Queue message after current work'
          : 'Send message';
 const composerDisabled = stopMode
  ? !connected || stopping || !stopTarget || !!stopRequest?.pending
  : sendBlocked || (!pending && ((!draft.trim() && !imageDrafts.length) || incompleteImages));
 const [composerNotice, setComposerNotice] = useState<{ session: string; text: string }>();
 const action = escapeInput(receipts.filter((r) => !recalled.current.has(r.id)));
 const escapeTarget =
  !blocked &&
  !busy &&
  !pending &&
  !settingsOpen &&
  !sessionDialog &&
  !preview &&
  !nav &&
  !inspectorOpen &&
  action &&
  !recalling.current
   ? JSON.stringify([selected, action.kind, action.input.id, action.input.attempt])
   : undefined;
 const { touchEnter, actionHint } = useComposerKeyboard(escapeTarget, () => {
  if (action) void recallOrInterrupt(action);
 });
 const composerHelp = !connected
  ? stopMode
    ? 'Reconnect to stop the Lead · Your draft is kept'
    : 'Connect to send · Your draft is kept'
  : stopMode
    ? stopping
      ? 'Stopping the Lead · Your draft is kept'
      : 'Use Stop to interrupt the Lead · Your draft is kept'
    : busy
      ? 'Waiting for Deck to confirm receipt'
      : recoveringDraft === selected
        ? 'Recovering unread input · Your draft is kept'
        : pending
          ? 'Retry retained input · New draft edits are kept'
          : liveTarget && queuedSend
            ? 'Queue message · Use Send now on eligible queued messages'
            : queuedSend
              ? 'Input will queue · Browser closure keeps native work running'
              : touchEnter
                ? 'Use Send to submit'
                : 'Enter to send · Shift + Enter for a new line';
 const keyboardStatus = actionHint
  ? action?.kind === 'recall'
    ? 'Press Esc again to recall your unread message'
    : 'Press Esc again to interrupt'
  : composerNotice?.session === selected
    ? composerNotice.text
    : '';
 const statusRef = useRef<HTMLDivElement>(null),
  lastStatus = useRef('');
 if (keyboardStatus) lastStatus.current = keyboardStatus;
 useDisclosureMotion(statusRef, !!keyboardStatus);
 useEffect(() => {
  if (!composerNotice) return;
  const timer = setTimeout(() => setComposerNotice(undefined), 3500);
  return () => clearTimeout(timer);
 }, [composerNotice]);

 function publishRecovery(owner: string, text: string) {
  const transient = volatileDrafts.current.get(owner);
  if (transient) {
   const recovered =
    transient.baseline && text.endsWith(transient.baseline)
     ? text.slice(0, -transient.baseline.length).trimEnd()
     : text;
   text = recovered && recovered !== transient.text ? recovered + '\n\n' + transient.text : transient.text;
   volatileDrafts.current.set(owner, { ...transient, text });
  }
  if (scope.current === owner) {
   draftRef.current = text;
   setDraft(text);
  }
 }
 function reconcileRecovery(next: Workspace) {
  const owner = scope.current,
   session = selectedRef.current;
  reconcileRecalls(
   localStorage,
   owner,
   session,
   next.receipts,
   (text) => publishRecovery(owner, text),
   (input) => images.recall(owner, input.attachments),
   () => images.visible(owner).map(item => item.attachment?.id),
  );
 }
 async function recallOrInterrupt(target: NonNullable<ReturnType<typeof escapeInput>>, explicitStop = false) {
  if (recalling.current || (sending.current && !explicitStop)) return;
  const input = target.input,
   owner = scope.current,
   epoch = selectionEpoch.current;
  const restore = target.kind === 'recall';
  recalling.current = { session: input.session, restore };
  if (restore) setRecoveringDraft(input.session);
  let interrupted = false;
  try {
   if (explicitStop || target.kind === 'interrupt') {
    const stopped = await cancel(input.id);
    if (!stopped) return false;
    interrupted = true;
    setComposerNotice({ session: input.session, text: 'Lead turn interrupted.' });
    if (target.kind === 'interrupt' || recalled.current.has(input.id)) return true;
   }
   const restored = await restoreInput(
    localStorage,
    owner,
    input,
    () =>
     request('POST', `/api/commands/${encodeURIComponent(input.id)}/recall`, {
      api: API,
      session: input.session,
      attempt: input.attempt,
     }),
    (text) => publishRecovery(owner, text),
    (input) => images.recall(owner, input.attachments),
    () => images.visible(owner).map(item => item.attachment?.id),
   );
   if (restored) {
    recalled.current.add(input.id);
    if (scope.current === owner && selectionEpoch.current === epoch)
     requestAnimationFrame(() => {
      if (scope.current !== owner || selectionEpoch.current !== epoch) return;
      const node = document.getElementById('prompt') as HTMLTextAreaElement | null;
      if (node && !node.disabled && !node.closest('[hidden],[inert]')) {
       node.focus({ preventScroll: true });
       node.setSelectionRange(node.value.length, node.value.length);
      }
     });
   }
   setComposerNotice({
    session: input.session,
    text: restored
     ? 'Unread message recalled. Your draft is kept.'
     : 'Recall could not be confirmed. Your draft is unchanged. Inspect the input receipt before retrying.',
   });
  } catch (e) {
   setComposerNotice({
    session: input.session,
    text:
     (explicitStop
      ? 'Interruption requested. Input was not confirmed unread; your draft is kept. '
      : 'Recall could not be confirmed. Your draft is kept. Inspect the input receipt before retrying. ') +
     String(e),
   });
  } finally {
   recalling.current = undefined;
   if (restore) setRecoveringDraft(undefined);
  }
  return interrupted;
 }

 async function stopLead() {
  if (!connected || !stopTarget || stopping || recalling.current) return;
  const request = { id: stopTarget.id, session: stopTarget.session, pending: true };
  setStopRequest(request);
  const stopped = await recallOrInterrupt(
   {
    kind:
     (stopTarget.phase === 'accepted' || stopTarget.phase === 'preparing') && stopTarget.dispatch_ms === null
      ? 'recall'
      : 'interrupt',
    input: stopTarget,
   },
   true,
  );
  setStopRequest(stopped ? { ...request, pending: false } : undefined);
 }
 async function send(eventTime: number) {
  if (
   sending.current ||
   sendBlocked ||
   (recalling.current?.restore && recalling.current.session === selectedRef.current)
  )
   return;
  const now = performance.now(),
   submittedAt = eventTime > 0 && eventTime <= now ? eventTime : now,
   owner = scope.current;
  let deadline: ReturnType<typeof setTimeout> | undefined;
  let submission: PendingCommand | undefined;
  try {
   const retained = pendingCommands(localStorage, scope.current, selectedRef.current)[0];
   if (retained) {
    if (retained.target === undefined)
     throw Error(
      'This older pending input has no attributable reply target. Its identity and draft are preserved; reconnect to reconcile its receipt before sending again.',
     );
    submission = retained;
   } else {
    if (messageBytes(draftRef.current) > messageByteLimit) return;
    if (!draftRef.current.trim() && !imageDrafts.length) return;
    if (imageLimitProblem(imageDrafts)) return;
    if (incompleteImages)
     throw Error('Finish or remove incomplete image uploads before sending. Your text is retained.');
    if (imageDrafts.length && mode !== 'session_v1' && mode !== 'read_only' && !mode.startsWith('ordinary_'))
     throw Error(
      'Images are available in Codex read-only and configured developer sessions. Choose a supported mode or remove images.',
     );
    const target = selectionRef.current?.sessionId === selectedRef.current ? selectionRef.current : null;
    submission = {
     id: crypto.randomUUID(),
     session: selectedRef.current,
     prompt: draftRef.current,
     mode,
     fresh,
     attachments: attachmentIds,
     target,
     queue: true,
    };
    captureSendMotion(
     submission.id,
     submission.session,
     composerInput.current?.form?.querySelector<HTMLElement>('button[type=submit]'),
    );
    submissionSelection.current = { id: submission.id, selection: selectionRef.current };
   }
   const p = submission,
    { id } = p;
   beginCommandTiming(id, submittedAt);
   sending.current = true;
   setBusy(true);
   setError('');
   following.current = true;
   const controller = new AbortController();
   const flight = { id, controller, reconciled: false };
   sendFlight.current = flight;
   deadline = setTimeout(() => controller.abort(), 10000);
   const admission = admitCommand(localStorage, owner, p, (method, path, body) => {
    pendingRef.current = id;
    setPending(id);
    markCommandRequest(id);
    return request(method, path, body, controller.signal, 'project', (response) =>
     markCommandHeaders(id, response),
    );
   });
   const accepted = await admission;
   if (!flight.reconciled) {
    observeCommandReceipt(accepted, 'http');
    setW((current) =>
     current
      ? {
         ...current,
         receipts: current.receipts.some((r) => r.id === id)
          ? current.receipts.map((r) => (r.id === id && r.revision < accepted.revision ? accepted : r))
          : [...current.receipts, accepted],
        }
      : current,
    );
    acknowledge(p, accepted, owner);
   }
  } catch (e) {
   if (sendFlight.current?.reconciled) return;
   if (e instanceof HttpError) {
    if (
     submission &&
     ([400, 413, 422].includes(e.status) || commandNotAccepted(e, submission.id, submission.session))
    )
     clearPending(submission, owner);
    if (e.status === 403) {
     denied.current = true;
     setConnected(false);
    }
   }
   if (submission) refreshPending();
   const message = sendFlight.current?.controller.signal.aborted
    ? 'Delivery is unconfirmed. Deck will check for the receipt.'
    : (e as Error).message;
   if (submission && pendingRef.current === submission.id) sendError.current = { id: submission.id, message };
   setError(message);
  } finally {
   clearTimeout(deadline);
   sendFlight.current = undefined;
   sending.current = false;
   setBusy(false);
  }
 }
 async function cancel(id: string) {
  try {
   await request('POST', `/api/commands/${encodeURIComponent(id)}/cancel`, {});
   return true;
  } catch (e) {
   setError((e as Error).message);
   return false;
  }
 }
 return {
  liveTarget,
  live,
  stopping,
  blocked,
  imageDrafts,
  stopMode,
  composerLabel,
  composerTitle,
  composerDisabled,
  touchEnter,
  composerHelp,
  keyboardStatus,
  statusRef,
  lastStatus,
  reconcileRecovery,
  stopLead,
  send,
  cancel,
 };
}
