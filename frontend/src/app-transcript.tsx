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
import { ContextWindowIndicator, contextCompactLimit, turnUsageReading } from './context-window';
import { useAutoCompact } from './auto-compact';
import type { Preview } from './images';
import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { receipt, type Workspace, type Receipt, type Mode } from './api';
import { DeckBrand } from './deck-logo';
import { quotaApi } from './app-workspace';
import { MobileComposerStatus, type useQuota } from './quota';
import type { useConversationScroll } from './use-conversation-scroll';

export function useTranscriptState(retainedHistory: boolean) {
 const transcript = useRef<HTMLElement>(null);
 const following = useRef(true);
 const [historyReady, setHistoryReady] = useState(false);
 const [positionedHistoryTarget, setPositionedHistoryTarget] = useState<string>();
 return {
  transcript, following, historyReady, setHistoryReady, positionedHistoryTarget, setPositionedHistoryTarget,
  loadingHistory: retainedHistory && !historyReady,
 };
}

type UseTranscriptPresenceOptions = {
 w: Workspace | undefined;
 connected: boolean;
 openingSession: { id: string; name: string; error?: string } | undefined;
 original: ReturnType<typeof useOriginalHistory>;
 selected: string;
 overlaysClosed: boolean;
 globalTerminals: boolean;
 transcript: React.RefObject<HTMLElement | null>;
 following: React.RefObject<boolean>;
 receipts: Receipt[];
 chatPaneVisible: boolean;
 terminalScope: string | undefined;
};

export function useTranscriptPresence({
 w,
 connected,
 openingSession,
 original,
 selected,
 overlaysClosed,
 globalTerminals,
 transcript,
 following,
 receipts,
 chatPaneVisible,
 terminalScope,
}: UseTranscriptPresenceOptions) {
 const notificationVisible = connected && !openingSession && overlaysClosed;
 const liveChatVisible = notificationVisible && !original.selection;
 const notificationSession = original.selection?.session || selected;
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
  !original.selection
   ? Math.max(
      0,
      ...receipts.flatMap((r) =>
       r.decisions.filter((d) => d.state === 'pending').map((d) => d.notificationSeq ?? 0),
      ),
     )
   : 0,
  overlaysClosed && (globalTerminals || !original.selection) ? terminalScope : undefined,
 );
 const displayReplies = useDisplayedReplies(
  quotaApi,
  liveChatVisible,
  selected,
  receipts.filter((r) => r.phase === 'completed').map((r) => r.id),
  receipts.reduce((a, r) => a + r.revision, 0),
 );
 const visibleReplyTarget = new URL(location.href).searchParams.get('reply') || '';
 const replyTarget = displayReplies.visibleReplies.find((reply) => reply.replyId === visibleReplyTarget);
 useEffect(() => {
  if (liveChatVisible && replyTarget)
   transcript.current
    ?.querySelector<HTMLElement>(`[data-reply-id="${visibleReplyTarget}"]`)
    ?.scrollIntoView({ block: 'center' });
 }, [liveChatVisible, selected, displayReplies.visibleReplies, visibleReplyTarget]);
 return {
  liveTranscriptActive: chatPaneVisible && liveChatVisible,
  newLiveSnapshot,
  captureSendMotion,
  displayReplies,
  visibleReplyTarget,
  replyCommand: replyTarget?.commandId,
 };
}

export function ConversationPane({ visible, liveTranscriptActive, sessionBodyVisible, conversation, loadingHistory, children }: {
 visible: boolean;
 liveTranscriptActive: boolean;
 sessionBodyVisible: boolean;
 conversation: Workspace['sessions'][number] | undefined;
 loadingHistory: boolean;
 children: React.ReactNode;
}) {
 const replySession = liveTranscriptActive && sessionBodyVisible && !loadingHistory ? conversation?.id : undefined;
 return <main className="chat-pane" id="panel-conversation" aria-label="Conversation" hidden={!visible}
  data-sidebar-reply-session={replySession}>{children}</main>;
}

type SessionTranscriptProps = {
 mobile: boolean;
 history: Pick<ReturnType<typeof useTranscriptState>, 'setHistoryReady' | 'positionedHistoryTarget' | 'setPositionedHistoryTarget'>;
 w: Workspace | undefined;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 selected: string;
 scope: React.RefObject<string>;
 setPreview: React.Dispatch<React.SetStateAction<Preview | undefined>>;
 mode: Mode;
 transcript: React.RefObject<HTMLElement | null>;
 following: React.RefObject<boolean>;
 scroll: Pick<ReturnType<typeof useConversationScroll>, 'jumpToken' | 'followTranscript' | 'onNewest' | 'onGap'>;
 receipts: Receipt[];
 terminalInventory: ReturnType<typeof useTerminalInventory>;
 runSnippet: (snippet: string) => void;
 liveTranscriptActive: boolean;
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
 history: { setHistoryReady, positionedHistoryTarget, setPositionedHistoryTarget },
 w,
 setError,
 connected,
 selected,
 scope,
 setPreview,
 mode,
 transcript,
 following,
 scroll: { jumpToken, followTranscript, onNewest, onGap },
 receipts,
 terminalInventory,
 runSnippet,
 liveTranscriptActive,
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
       liveChatVisible: liveTranscriptActive,
       newLiveSnapshot,
       followTranscript,
       visibleReplies: displayReplies.visibleReplies,
       replyVisible: liveTranscriptActive,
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
 scroll: Pick<ReturnType<typeof useConversationScroll>, 'awayFromLatest' | 'jumpToLatest'>;
 receipts: Receipt[];
 contextReceipt: Receipt | undefined;
 leadContext: import('./context-window').ContextReading | undefined;
 conversation: Workspace['sessions'][number] | undefined;
};

function leadTurnUsage(r:ConversationFeedbackProps['contextReceipt']){
 return turnUsageReading(r?.context,r?.attempt,r?.thread,r?.turn);
}

export function ConversationFeedback({
 connected,
 mobile,
 busy,
 autoCompact,
 pending,
 selected,
 conversationFloat,
 scroll: { awayFromLatest, jumpToLatest },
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
      observation={leadContext} turnUsage={leadTurnUsage(contextReceipt)}
      compactLimit={contextCompactLimit(leadContext, autoCompact.data)}
     />}
    </ProcessingProgress>
   </div>
  </div>
 );
}

export function MobileConversationStatus({
 selected, quota, connected, leadContext, autoCompact, contextReceipt, receipts, scroll,
}: Pick<ConversationFeedbackProps, 'selected' | 'connected' | 'leadContext' | 'autoCompact' | 'contextReceipt' |
 'receipts' | 'scroll'> & { quota: ReturnType<typeof useQuota> }) {
 return <div className="mobile-composer-status-row">
  <MobileComposerStatus key={selected} quota={quota} connected={connected} observation={leadContext} turnUsage={leadTurnUsage(contextReceipt)}
   compactLimit={contextCompactLimit(leadContext, autoCompact.data)}
   resetKey={String(contextReceipt ? receipts.indexOf(contextReceipt) + 1 : 1)}/>
  {scroll.awayFromLatest && <JumpToLatest onClick={scroll.jumpToLatest}/>}
 </div>;
}

function JumpToLatest({ onClick }: { onClick: () => void }) {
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
