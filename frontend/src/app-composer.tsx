import { messageByteLimit, messageBytes } from './message-size';
import { useActivity, LiveActivity } from './activity';
import { useOriginalHistory } from './history';
import { ComposerAction } from './composer-action';
import { useLiveSteering } from './live-steering';
import { InputQueue } from './input-queue-view';
import { DictationControl, type DraftStore } from './dictation/composer';
import { ComposerQuota, useQuota } from './quota';
import { composerEnterSubmits } from './composer-keyboard';
import { useImages, ImagePicker, imageURL, type Preview } from './images';
import type { ContentMode } from './preferences';
import React from 'react';
import { receipt, type Workspace, type Receipt, type Mode } from './api';
import { SessionDecisions, type DecisionSelection } from './decisions';

type SessionComposerProps = {
 decisionSelection: DecisionSelection | undefined;
 selectDecision: (value: DecisionSelection | undefined) => void;
 w: Workspace | undefined;
 setError: React.Dispatch<React.SetStateAction<string>>;
 connected: boolean;
 busy: boolean;
 quota: ReturnType<typeof useQuota>;
 mobileStatus: React.ReactNode;
 original: ReturnType<typeof useOriginalHistory>;
 draft: string;
 setDraft: React.Dispatch<React.SetStateAction<string>>;
 pending: string;
 selected: string;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 removeImageMotion: (node: HTMLElement | null) => void;
 images: ReturnType<typeof useImages>;
 setPreview: React.Dispatch<React.SetStateAction<Preview | undefined>>;
 legacy: string;
 setLegacy: React.Dispatch<React.SetStateAction<string>>;
 sessionDialog: 'new' | 'assignments' | 'transition' | null;
 mode: Mode;
 setDictationSettings: React.Dispatch<React.SetStateAction<boolean>>;
 settingsOpen: boolean;
 setSettingsOpen: React.Dispatch<React.SetStateAction<boolean>>;
 tab: string;
 nav: boolean;
 setRetry: React.Dispatch<React.SetStateAction<number>>;
 contentMode: ContentMode;
 composerDock: React.RefObject<HTMLDivElement | null>;
 composerWrap: React.RefObject<HTMLDivElement | null>;
 bindComposerInput: (input: HTMLTextAreaElement | null) => (() => void) | undefined;
 draftRef: React.RefObject<string>;
 following: React.RefObject<boolean>;
 dictationDrafts: DraftStore;
 store: (key: string, value: string) => void;
 narrow: boolean;
 receipts: Receipt[];
 activity: ReturnType<typeof useActivity>;
 conversation: Workspace['sessions'][number] | undefined;
 liveTarget: Receipt | undefined;
 live: ReturnType<typeof useLiveSteering>;
 stopping: boolean;
 claudeLead: boolean;
 blocked: boolean;
 imageDrafts: import('./images').ImageDraft[];
 stopMode: boolean;
 composerLabel: string;
 composerTitle: string;
 composerDisabled: boolean;
 touchEnter: boolean;
 composerHelp: string;
 keyboardStatus: string;
 statusRef: React.RefObject<HTMLDivElement | null>;
 lastStatus: React.RefObject<string>;
 stopLead: () => Promise<void>;
 send: (eventTime: number) => Promise<void>;
 queueControl: (paused: boolean) => Promise<void>;
};

export function SessionComposer({
 decisionSelection,
 selectDecision,
 w,
 setError,
 connected,
 busy,
 quota,
 mobileStatus,
 original,
 draft,
 setDraft,
 pending,
 selected,
 scope,
 selectedRef,
 removeImageMotion,
 images,
 setPreview,
 legacy,
 setLegacy,
 sessionDialog,
 mode,
 setDictationSettings,
 settingsOpen,
 setSettingsOpen,
 tab,
 nav,
 setRetry,
 contentMode,
 composerDock,
 composerWrap,
 bindComposerInput,
 draftRef,
 following,
 dictationDrafts,
 store,
 narrow,
 receipts,
 activity,
 conversation,
 liveTarget,
 live,
 stopping,
 claudeLead,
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
 stopLead,
 send,
 queueControl,
}: SessionComposerProps) {
 const bytes = React.useMemo(() => messageBytes(draft), [draft]);
 const oversized = bytes > messageByteLimit;
 const statusLine = narrow ? mobileStatus : undefined;
 const acceptsImages = !pending && (mode === 'session_v1' || mode === 'read_only' || mode.startsWith('ordinary_'));
 const [dictationPreview, setDictationPreview] = React.useState('');
 const dictationPreviewNode = React.useRef<HTMLOutputElement>(null);
 React.useLayoutEffect(() => {
  const node = dictationPreviewNode.current;
  if (node) node.scrollTop = node.scrollHeight;
 }, [dictationPreview]);

 return (
  <div ref={composerDock} className="composer-dock">
   {mode === 'session_v1' && (
    <SessionDecisions
     session={selected}
     connected={connected}
     busy={busy || !!pending}
     revision={
      (w?.decision_revisions?.[selected] ?? 0) +
      ':' +
      receipts.map((receipt) => receipt.id + ':' + receipt.revision).join(',')
     }
     selection={decisionSelection}
     onReply={selectDecision}
     onClear={() => selectDecision(undefined)}
     onError={setError}
    />
   )}
   {legacy && (
    <p className="activity-meta">
     An unassigned draft from an earlier client is retained.{' '}
     <button
      type="button"
      className="quiet"
      disabled={!selected || busy}
      onClick={() => {
       store('draft', legacy);
       setDraft(legacy);
       draftRef.current = legacy;
       setLegacy('');
      }}
     >
      Copy saved draft here
     </button>
    </p>
   )}
   <LiveActivity steps={activity.page?.live ?? []} receipts={receipts} connected={connected} />
   <InputQueue
    key={scope.current}
    receipts={receipts}
    session={selected}
    connected={connected}
    steerable={w?.steerable_queued}
    sendingLive={live.pending}
    onSendNow={
     liveTarget && !blocked && !stopping
      ? (input) => {
         following.current = true;
         live.send(liveTarget, input);
        }
      : undefined
    }
    paused={mode !== 'session_v1' && !!w?.queue_paused}
    onPause={mode === 'session_v1' ? undefined : (paused) => void queueControl(paused)}
    onRefresh={() => setRetry((v) => v + 1)}
    onError={setError}
   />
   <div ref={composerWrap} className="composer-wrap" hidden={!conversation}>
    <section className="image-drafts" aria-label="Attached images" hidden={!imageDrafts.length}>
     <ul>
      {imageDrafts.map((v, i) => (
       <li key={v.id} className="image-draft">
        <button
         type="button"
         className="quiet image-thumbnail"
         aria-label={`Preview attached image ${i + 1}`}
         onClick={() =>
          setPreview({ src: v.src || (v.attachment ? imageURL(selected, v.attachment.id) : ''), name: v.name })
         }
        >
         {(v.src || v.attachment) && (
          <img src={v.src || imageURL(selected, v.attachment!.id)} alt="" width="56" height="56" />
         )}
         <span>{v.name}</span>
        </button>
        <button
         type="button"
         className="quiet image-remove"
         aria-label={`Remove attached image ${i + 1}`}
         disabled={busy || !!pending}
         onClick={(e) => {
          removeImageMotion(e.currentTarget.closest('li'));
          images.remove(scope.current, selected, v.id);
          document.getElementById('prompt')?.focus({ preventScroll: true });
         }}
        >
         ×
        </button>
        <small role="status">
         {v.status === 'ready' ? 'Ready' : v.status === 'uploading' ? 'Uploading…' : 'Upload failed'}
        </small>
        {v.error && (
         <p className="image-error" role="alert">
          {v.error}
         </p>
        )}
        {v.status === 'error' && v.file && (
         <button
          type="button"
          className="quiet image-retry"
          onClick={() => images.retry(scope.current, selected, v.id)}
         >
          Retry upload
         </button>
        )}
       </li>
      ))}
     </ul>
    </section>
    <div
     ref={statusRef}
     role="status"
     hidden={!keyboardStatus}
     inert={!keyboardStatus}
     className="composer-interrupt-hint"
    >
     {lastStatus.current}
    </div>
    {(live.pending || live.notice) && (
     <p className="activity-meta steering-status" role="status">
      {live.notice ?? 'Checking live delivery…'}
      {live.retry && (
       <button type="button" className="quiet" disabled={!connected} onClick={live.retry}>
        Retry send now
       </button>
      )}
     </p>
    )}
    {statusLine}
    <form
     className="composer"
     onSubmit={(e) => {
      e.preventDefault();
      void send(e.timeStamp);
     }}
    >
     <label htmlFor="prompt" className="sr-only">
      {mode === 'session_v1'
       ? claudeLead
         ? 'Message Claude Code'
         : 'Message your team'
       : 'Ask a read-only question'}
     </label>
     <textarea
      ref={bindComposerInput}
      onPaste={(e) => {
       const files = Array.from(e.clipboardData.items)
        .filter((v) => v.kind === 'file' && v.type.startsWith('image/'))
        .map((v) => v.getAsFile())
        .filter((v): v is File => !!v);
       if (files.length) {
        if (!e.clipboardData.getData('text/plain')) e.preventDefault();
        if (!acceptsImages) {
         setError(
          'Resolve pending input and choose read-only or a configured developer session before attaching images.',
         );
         return;
        }
        images.add(scope.current, selectedRef.current, files);
       }
      }}
      id="prompt"
      aria-describedby="composer-help message-size"
      aria-invalid={oversized}
      placeholder={mode === 'session_v1' ? 'Message your team…' : 'Describe what you want to understand…'}
      value={draft}
      onChange={(e) => {
       const value = e.target.value;
       setDraft(value);
       draftRef.current = value;
       try {
        store('draft', value);
       } catch (err) {
        setError(String(err));
       }
      }}
      onKeyDown={(e) => {
       if (
        composerEnterSubmits(
         {
          key: e.key,
          shiftKey: e.shiftKey,
          isComposing: e.nativeEvent.isComposing || e.keyCode === 229,
          defaultPrevented: e.defaultPrevented,
         },
         touchEnter,
        )
       ) {
        e.preventDefault();
        if (!e.repeat) void send(e.timeStamp);
       }
      }}
     />
     {dictationPreview && (
      <output ref={dictationPreviewNode} className="dictation-preview" aria-live="off" aria-label="Dictation in progress" dir="auto">
       {dictationPreview}
      </output>
     )}
     <div id="message-size" className="message-size">
      {oversized && <strong role="alert">Message too long. Shorten it to send. </strong>}
      {bytes.toLocaleString()} / {messageByteLimit.toLocaleString()} bytes
     </div>
     <div className="composer-footer">
      {!statusLine && <ComposerQuota quota={quota} connected={connected} />}
      <div className="composer-actions">
       <ImagePicker
        owner={scope.current + '|' + selected}
        disabled={!connected || !selected || busy || !acceptsImages}
        onFiles={(files, owner) => {
         const [source, session] = owner.split('|');
         if (source && session) images.add(source, session, files);
        }}
       />
       <DictationControl
        sessionId={selected}
        drafts={dictationDrafts}
        onPreview={setDictationPreview}
        navigationKey={Number(
         !!original.selection ||
          settingsOpen ||
          nav ||
          !!sessionDialog ||
          (narrow ? tab !== 'conversation' : contentMode === 'workspace'),
        )}
        disabled={!!original.selection || !connected || !selected || busy || !!pending}
        onSettings={() => {
         setSettingsOpen(true);
         setDictationSettings(true);
        }}
       />
       <span id="composer-help" className={statusLine ? "sr-only" : undefined}>{composerHelp}</span>
       <ComposerAction
        stop={stopMode}
        stopping={stopMode && stopping}
        disabled={composerDisabled || (!stopMode && !pending && oversized)}
        label={composerLabel}
        title={composerTitle}
        onStop={() => void stopLead()}
       />
      </div>
     </div>
    </form>
   </div>
   {pending && !busy && (
    <p className="activity-meta pending">
     Delivery is unconfirmed. Deck is checking for the receipt. You can retry the retained message. Newer draft
     edits are kept.
    </p>
   )}
  </div>
 );
}
