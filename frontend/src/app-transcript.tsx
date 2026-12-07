import { useTerminalInventory } from './terminal/inventory';
import { RunInTerminal } from './terminal/bridges';
import { ProcessingProgress } from './processing-progress';
import { useDisplayedReplies } from './lead-replies';
import { useSentMessageMotion } from './chat-motion';
import { usePushPresence } from './push-notifications';
import { useOriginalHistory, OriginalMessages } from './history';
import { conversationTimeline, timelineRowCost } from './conversation-timeline';
import { renderConversationRow } from './conversation-row';
import { LiveTranscriptWindow } from './transcript-window';
import { ContextWindowIndicator, contextCompactLimit } from './context-window';
import { useAutoCompact } from './auto-compact';
import type { Preview } from './images';
import React, { useEffect, useLayoutEffect, useRef } from 'react';
import { receipt, type Workspace, type Receipt, type Mode } from './api';
import { DeckBrand } from './deck-logo';
import { quotaApi } from './app-workspace';

type UseTranscriptPresenceOptions = {
 w: Workspace | undefined;
 connected: boolean;
 openingSession: { id: string; name: string; error?: string } | undefined;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 globalTerminals: boolean;
 settingsOpen: boolean;
 nav: boolean;
 transcript: React.RefObject<HTMLElement | null>;
 following: React.RefObject<boolean>;
 receipts: Receipt[];
 notificationSession: string;
 terminalScope: string | undefined;
};

export function useTranscriptPresence({
 w,
 connected,
 openingSession,
 original,
 selected,
 sessionDialog,
 globalTerminals,
 settingsOpen,
 nav,
 transcript,
 following,
 receipts,
 notificationSession,
 terminalScope,
}: UseTranscriptPresenceOptions) {
 const notificationVisible =
  connected && !openingSession && !settingsOpen && !nav && !sessionDialog && (!!original.selection || true);
 const liveChatVisible = notificationVisible && !original.selection;
 const transcriptSnapshot = useRef<{ session: string; workspace: Workspace | undefined } | undefined>(undefined);
 const priorTranscript = transcriptSnapshot.current;
 const newLiveSnapshot =
  liveChatVisible && priorTranscript?.session === selected && priorTranscript.workspace !== w;
 useLayoutEffect(() => {
  transcriptSnapshot.current = liveChatVisible ? { session: selected, workspace: w } : undefined;
 }, [liveChatVisible, selected, w]);
 const captureSendMotion = useSentMessageMotion(w?.receipts, selected, liveChatVisible, transcript, following);
 usePushPresence(
  quotaApi,
  connected,
  notificationSession,
  notificationVisible,
  !original.selection && notificationSession === selected
   ? Math.max(
      0,
      ...receipts.flatMap((r) =>
       r.decisions.filter((d) => d.state === 'pending').map((d) => d.notificationSeq ?? 0),
      ),
     )
   : 0,
  !settingsOpen && !nav && !sessionDialog && (globalTerminals || !original.selection) ? terminalScope : undefined,
 );
 const displayReplies = useDisplayedReplies(
  quotaApi,
  notificationVisible && !original.selection,
  selected,
  receipts.filter((r) => r.phase === 'completed').map((r) => r.id),
  receipts.reduce((a, r) => a + r.revision, 0),
 );
 const visibleReplyTarget = new URL(location.href).searchParams.get('reply') || '';
 const replyCommand = displayReplies.visibleReplies.find((r) => r.replyId === visibleReplyTarget)?.commandId;
 useEffect(() => {
  if (
   notificationVisible &&
   !original.selection &&
   displayReplies.visibleReplies.some((r) => r.replyId === visibleReplyTarget)
  )
   transcript.current
    ?.querySelector<HTMLElement>(`[data-reply-id="${visibleReplyTarget}"]`)
    ?.scrollIntoView({ block: 'center' });
 }, [notificationVisible, selected, displayReplies.visibleReplies, visibleReplyTarget]);
 return {
  notificationVisible,
  liveChatVisible,
  newLiveSnapshot,
  captureSendMotion,
  displayReplies,
  visibleReplyTarget,
  replyCommand,
 };
}

type SessionTranscriptProps = {
 mobile: boolean;
 setHistoryReady: React.Dispatch<React.SetStateAction<boolean>>;
 positionedHistoryTarget: string | undefined;
 setPositionedHistoryTarget: React.Dispatch<React.SetStateAction<string | undefined>>;
 w: Workspace | undefined;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 scope: React.RefObject<string>;
 setPreview: React.Dispatch<React.SetStateAction<Preview | undefined>>;
 mode: Mode;
 transcript: React.RefObject<HTMLElement | null>;
 following: React.RefObject<boolean>;
 jumpToken: number;
 followTranscript: () => void;
 onNewest: (newest: boolean) => void;
 onGap: (gap: boolean) => void;
 receipts: Receipt[];
 terminalInventory: ReturnType<typeof useTerminalInventory>;
 runSnippet: (snippet: string) => void;
 notificationVisible: boolean;
 liveChatVisible: boolean;
 newLiveSnapshot: boolean;
 displayReplies: ReturnType<typeof useDisplayedReplies>;
 visibleReplyTarget: string;
 replyCommand: string | undefined;
 memberActivity: Map<string, import('./activity-model').Step>;
 conversation: Workspace['sessions'][number] | undefined;
 retainedHistory: boolean;
 selectedProject: Workspace['sessions'][number]['project'];
 previousFolder: boolean;
 claudeLead: boolean;
};

export function SessionTranscript({
 mobile,
 setHistoryReady,
 positionedHistoryTarget,
 setPositionedHistoryTarget,
 w,
 setError,
 connected,
 original,
 selected,
 scope,
 setPreview,
 mode,
 transcript,
 following,
 jumpToken,
 followTranscript,
 onNewest,
 onGap,
 receipts,
 terminalInventory,
 runSnippet,
 notificationVisible,
 liveChatVisible,
 newLiveSnapshot,
 displayReplies,
 visibleReplyTarget,
 replyCommand,
 memberActivity,
 conversation,
 retainedHistory,
 selectedProject,
 previousFolder,
 claudeLead,
}: SessionTranscriptProps) {
 return (
  <section ref={transcript} id="conversation" className="conversation" tabIndex={0} aria-label="Recorded messages">
   {conversation && retainedHistory && (
    <OriginalMessages
     jumpToken={jumpToken}
     onGap={onGap}
     key={selected}
     session={selected}
     name={conversation.title}
     onReady={setHistoryReady}
     viewport={transcript}
     onHistoryTarget={() => setPositionedHistoryTarget(selected + ':' + visibleReplyTarget)}
     onBrowse={() => {
      following.current = false;
     }}
    />
   )}
   {w && !conversation && (
    <div className="empty">
     <DeckBrand large />
     <h2>{w.projects?.length ? 'Create a conversation' : 'Add your first project'}</h2>
     <p>
      {w.projects?.length
       ? 'Choose a project in the sidebar to start a conversation.'
       : 'Choose Add project in the sidebar and enter its directory.'}
     </p>
    </div>
   )}
   {conversation && !receipts.length && !retainedHistory && (
    <div className="empty">
     <DeckBrand large />
     <h2>What are we working on?</h2>
     <p>
      {mode === 'session_v1'
       ? claudeLead
         ? 'Send a message to Claude Code.'
         : 'Send a message to start working with your team.'
       : 'Ask Codex to explain a file or trace how something works. Review proposed changes before allowing an edit, or ask a read-only question.'}
     </p>
    </div>
   )}
   <RunInTerminal.Provider
    value={selectedProject && !previousFolder && terminalInventory.items ? runSnippet : undefined}
   >
    <LiveTranscriptWindow
     jumpToken={jumpToken}
     selectNewestOnJump={mobile}
     onNewest={onNewest}
     preferStart={
      retainedHistory && !!visibleReplyTarget && positionedHistoryTarget === selected + ':' + visibleReplyTarget
     }
     limit={retainedHistory ? 60 : 120}
     rowCost={timelineRowCost}
     focusKey={replyCommand ? 'receipt:' + replyCommand : undefined}
     key={selected}
     rows={conversationTimeline(receipts, w?.tasks ?? [], selected)}
     viewport={transcript}
     following={following}
    >
     {(row) =>
      renderConversationRow(row, {
       memberActivity,
       connected,
       receipts,
       setPreview,
       setError,
       liveChatVisible,
       newLiveSnapshot,
       followTranscript,
       visibleReplies: displayReplies.visibleReplies,
       replyVisible: notificationVisible && !original.selection,
       transcript,
       onDisplayed: displayReplies.displayed,
       storageScope: scope,
      })
     }
    </LiveTranscriptWindow>
   </RunInTerminal.Provider>
  </section>
 );
}

type ConversationFeedbackProps = {
 connected: boolean;
 mobile: boolean;
 busy: boolean;
 autoCompact: ReturnType<typeof useAutoCompact>;
 pending: string;
 selected: string;
 conversationFloat: React.RefObject<HTMLDivElement | null>;
 awayFromLatest: boolean;
 jumpToLatest: () => void;
 receipts: Receipt[];
 contextReceipt: Receipt | undefined;
 leadContext: import('./context-window').ContextReading | undefined;
 conversation: Workspace['sessions'][number] | undefined;
};

export function ConversationFeedback({
 connected,
 mobile,
 busy,
 autoCompact,
 pending,
 selected,
 conversationFloat,
 awayFromLatest,
 jumpToLatest,
 receipts,
 contextReceipt,
 leadContext,
 conversation,
}: ConversationFeedbackProps) {
 return (
  <div className="conversation-feedback">
   {!mobile && awayFromLatest && <JumpToLatest onClick={jumpToLatest} />}
   <div ref={conversationFloat} className="conversation-float-stack">
    <ProcessingProgress rows={receipts} connected={connected} sending={busy} unconfirmed={!!pending && !busy}>
     {!mobile && <ContextWindowIndicator
      owner="Lead"
      resetKey={`${selected}:${conversation?.contract?.generation ?? ''}:${conversation?.native?.thread ?? ''}:${contextReceipt?.attempt ?? ''}:${contextReceipt ? receipts.indexOf(contextReceipt) + 1 : 0}`}
      observation={leadContext}
      compactLimit={contextCompactLimit(leadContext, autoCompact.data)}
     />}
    </ProcessingProgress>
   </div>
  </div>
 );
}

export function JumpToLatest({ onClick }: { onClick: () => void }) {
 return (
  <button
   type="button"
   className="jump-latest-icon"
   aria-label="Jump to latest message"
   title="Jump to latest message"
   onClick={onClick}
  >
   <svg
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    strokeWidth="2"
    strokeLinecap="round"
    strokeLinejoin="round"
    aria-hidden="true"
    focusable="false"
   >
    <path d="M12 5v14m-6-6 6 6 6-6" />
   </svg>
  </button>
 );
}
