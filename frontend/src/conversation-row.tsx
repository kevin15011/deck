import {ProviderRetry} from './provider-retry';
import React,{type RefObject} from 'react';
import {active,phase,type Receipt} from './api';
import type {Step} from './activity-model';
import type {TimelineRow} from './conversation-timeline';
import {imageURL,type Preview} from './images';
import {InlineSubagent} from './inline-subagents';
import {LeadReplyText,leadMessageText,type useDisplayedReplies} from './lead-replies';
import {leadMessageTimes,partitionLeadSegments} from './lead-segments';
import {resendQueuedSteer,waiting,unknownOutcome} from './live-steering';
import {Markdown} from './markdown';
import {MessageCopy,MessageTime} from './message-copy';
import {isPendingPermission} from './permission-dock';
import {runnerMaintenanceWait} from './processing-progress';
import {Review} from './review';
import {RunnerMark} from './runner-mark';
import {SkillsLoaded} from './skills-loaded';
import {ExecutionNotice} from './execution-issue';

type DisplayedReplies=ReturnType<typeof useDisplayedReplies>;
type ConversationRowOptions={
 memberActivity:ReadonlyMap<string,Step>;
 connected:boolean;
 receipts:Receipt[];
 setPreview:(preview:Preview)=>void;
 setError:(message:string)=>void;
 liveChatVisible:boolean;
 newLiveSnapshot:boolean;
 followTranscript:()=>void;
 visibleReplies:DisplayedReplies['visibleReplies'];
 replyVisible:boolean;
 transcript:RefObject<HTMLElement|null>;
 onDisplayed:DisplayedReplies['displayed'];
 storageScope:RefObject<string>;
};

export function renderConversationRow(row:TimelineRow,{
 memberActivity,connected,receipts,setPreview,setError,liveChatVisible,newLiveSnapshot,
 followTranscript,visibleReplies,replyVisible,transcript,onDisplayed,storageScope,
}:ConversationRowOptions){
 if(row.task)return <InlineSubagent task={row.task} attempt={row.attempt} step={memberActivity.get(row.task.id)} connected={connected}/>;
 const r=row.receipt;
 const times=leadMessageTimes(r.message_times,r.presentation?.recorded_runner,r.phase);
 const segments=partitionLeadSegments(r.text,times);
 return <div className="exchange" id={"exchange-"+r.id} key={r.id}>
  {!r.continuation&&<article className="message user user-message">
   <div className="message-meta"><strong>You</strong><MessageTime timestamp={r.accepted_ms}/><MessageCopy text={r.prompt}/></div>
   <div className="slice-prompt"><Markdown text={r.prompt}/></div>
   <div className="image-references">
    {r.attachments.map((a,i)=><button key={a.id} type="button" className="quiet image-reference" aria-label={`View image ${i+1}`}
      onClick={()=>setPreview({src:imageURL(r.session,a.id),name:`Image ${i+1} · ${a.width} × ${a.height}`})}>
     <img src={imageURL(r.session,a.id)} alt="" width="56" height="56" loading="lazy"/>Image {i+1}
    </button>)}
   </div>
  </article>}
  {r.steering?.filter(s=>s.state==='accepted'||s.state==='uncertain').map(s=>{
   const liveImages=s.queuedSource?receipts.find(q=>q.id===s.queuedSource!.id)?.attachments??[]:[];
   return <article className="message user user-message" key={s.id}>
    <div className="message-meta">
     <strong>You</strong>
     <span title={s.state==='accepted'&&r.presentation?.recorded_runner==='opencode'
      ?'OpenCode received this message. The model may read it on the next turn.'
      :undefined}>{s.state==='accepted'
      ?(r.presentation?.recorded_runner==='opencode'?'Received by OpenCode':'Sent live')
      :s.resendRequested?'Resend requested':active(r)?waiting:'Live delivery unconfirmed'}</span>
     {s.state==='uncertain'&&!s.resendRequested&&<button className="quiet" type="button" disabled={!connected||active(r)||r.phase==='uncertain'}
       title={active(r)?waiting:unknownOutcome}
       onClick={()=>void resendQueuedSteer(r.id,s.id).catch(e=>setError((e as Error).message))}>Resend message</button>}
     <MessageTime timestamp={s.admittedMs}/>
     <MessageCopy text={s.text}/>
    </div>
    {s.state==='uncertain'&&!s.resendRequested&&!active(r)&&<p className="activity-meta">{unknownOutcome}</p>}
    {s.text&&<div className="slice-prompt"><Markdown text={s.text}/></div>}
    {liveImages.length>0&&<div className="image-references">
     {liveImages.map((a,i)=><button key={a.id} type="button" className="quiet image-reference" aria-label={`View image ${i+1}`}
       onClick={()=>setPreview({src:imageURL(r.session,a.id),name:`Image ${i+1} · ${a.width} × ${a.height}`})}>
      <img src={imageURL(r.session,a.id)} alt="" width="56" height="56" loading="lazy"/>Image {i+1}
     </button>)}
    </div>}
   </article>;
  })}
  <article className="message lead assistant-message">
   <div className="message-meta">
    <strong className="message-author">{r.presentation?.recorded_runner&&<RunnerMark runner={r.presentation.recorded_runner}/>}<span>Lead</span></strong>
    <span>{r.presentation?.recorded_runner||'Runner unavailable'}{r.model?' · '+r.model:''}</span>
    {r.phase!=='completed'&&<span className="phase">{phase(r)}</span>}
    <MessageTime label="Response started"
      timestamp={segments?segments.answers[0]?.at_ms??null:times?.[0]?.at_ms??r.first_output_ms}/>
    <MessageCopy text={segments?.answers.map(part=>part.text).join('\n\n')??leadMessageText(r.text,0,times?.[1]?.start)}/>
   </div>
   <ExecutionNotice record={r} className="activity-meta"/>
   <div className="answer">
    <LeadReplyText screenshots={{session:r.session,images:r.leadImages,onPreview:setPreview}}
      times={times} text={r.text} running={active(r)} live={liveChatVisible&&active(r)}
      attempt={r.attempt} revealOnMount={newLiveSnapshot&&active(r)} onGrowth={followTranscript}
      fallback={r.phase==='queued'
       ?(r.detail.startsWith('Waiting for subagent ')||runnerMaintenanceWait(r.detail)?r.detail:'Waiting in the queue; definitely undispatched.')
       :active(r)?'Awaiting native output…':'No native answer was recorded.'}
      reply={visibleReplies.find(p=>p.commandId===r.id)} visible={replyVisible} root={transcript} onDisplayed={onDisplayed}/>
   </div>
   {r.phase==='running'&&!r.cancel_requested&&<ProviderRetry key={r.attempt} context={r.context}
    acknowledgedMs={r.acknowledgment_ms} firstActivityMs={r.first_activity_ms}
    awaitingCodexOutput={r.presentation?.recorded_runner==='codex'&&r.first_output_ms==null&&
     !r.decisions.some(d=>!d.task&&isPendingPermission(d))}/>}
   <SkillsLoaded key={r.attempt} skills={r.skillsLoaded}/>
   {r.decisions.filter(d=>!isPendingPermission(d)).map(d=><Review conversation onResize={()=>{followTranscript();}}
     storageScope={storageScope.current} key={d.id} d={d} onError={setError} connected={connected}/>)}
   {r.native_reset&&<p role="status" className="activity-meta">{r.native_reset}</p>}
  </article>
 </div>;
}
