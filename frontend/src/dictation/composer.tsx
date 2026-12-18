import React,{useEffect,useLayoutEffect,useRef,useState} from 'react';
import {gsap,reducedMotion,useContentMotion} from './motion';
export interface DraftStore {get(id:string):string|undefined;set(id:string,value:string):void}
import {CleanupFailure,dictation,dictationMessage} from './contract';
import {captureAvailable,startCapture,type Capture} from './capture';
import {insertDictation} from './audio-pcm';
import {livePreview,livePreviewEnabled,transcribeFinal} from './live-preview';
type Job={
 preview?:ReturnType<typeof livePreview>;
 controller:AbortController;
 initial:string;
 selection?:[number,number];
 limited:boolean;
 transcribing:boolean;
 capture?:Capture;
};

export function DictationControl({sessionId,drafts,navigationKey,disabled,onSettings}:{sessionId:string;drafts:DraftStore;navigationKey:number;disabled:boolean;onSettings:()=>void}){
 const previewText=useRef<HTMLDivElement>(null);
 const [cleanupWarning,setCleanupWarning]=useState('');
 const [preview,setPreview]=useState('');
 useLayoutEffect(()=>{
  const text=previewText.current;
  if(text)text.scrollTop=text.scrollHeight;
 },[preview]);
 const [phase,setPhase]=useState<'idle'|'checking'|'permission'|'recording'|'retained'|'transcribing'>('idle'),[notice,setNotice]=useState(''),[announcement,setAnnouncement]=useState(''),[seconds,setSeconds]=useState(0),[limitSeconds,setLimitSeconds]=useState(300);
 const work=useRef<Job|undefined>(undefined),surface=useRef<HTMLDivElement>(null),status=useRef<HTMLDivElement>(null),meter=useRef<HTMLSpanElement>(null),startButton=useRef<HTMLButtonElement>(null),stopButton=useRef<HTMLButtonElement>(null),restoreFocus=useRef(false);
 const insertion=useRef<{draft:string;caret:number}|undefined>(undefined);
 useLayoutEffect(()=>{
  const next=insertion.current;
  insertion.current=undefined;
  if(!next||phase!=='idle')return;
  const input=document.getElementById('prompt') as HTMLTextAreaElement|null;
  if(input?.value!==next.draft)return;
  if(document.activeElement===document.body||surface.current?.contains(document.activeElement))input.focus({preventScroll:true});
  if(document.activeElement===input)input.setSelectionRange(next.caret,next.caret);
 },[phase]);
 function release(){
  const job=work.current;
  work.current=undefined;
  job?.preview?.stop();
  job?.controller.abort();
  job?.capture?.cancel();
 }
 function cancel(message='Dictation cancelled.'){
  release();
  setPhase('idle');setPreview('');setNotice(message);setAnnouncement('');
 }
 useLayoutEffect(()=>{setCleanupWarning('');},[sessionId]);
 useLayoutEffect(()=>{cancel('');return release;},[sessionId,navigationKey,disabled,drafts]);
 useEffect(()=>{
  const interrupt=()=>{if(work.current)cancel('Recording interrupted. Your draft is kept.');};
  const visibility=()=>{if(document.hidden&&!work.current?.transcribing)interrupt();};
  document.addEventListener('visibilitychange',visibility);
  window.addEventListener('pagehide',interrupt);
  return()=>{
   document.removeEventListener('visibilitychange',visibility);
   window.removeEventListener('pagehide',interrupt);
  };
 },[]);
 useEffect(()=>{if(phase!=='recording')return;setSeconds(0);const timer=setInterval(()=>setSeconds(n=>n+1),1000);return()=>clearInterval(timer);},[phase]);
 useLayoutEffect(()=>{if(phase==='idle'&&restoreFocus.current){restoreFocus.current=false;startButton.current?.focus({preventScroll:true});}if(phase==='recording'&&(document.activeElement===startButton.current||document.activeElement===document.body))stopButton.current?.focus({preventScroll:true});},[phase]);
 useContentMotion(status,phase);
 useEffect(()=>{const bar=meter.current;return()=>{if(bar)gsap.killTweensOf(bar);};},[phase]);
 async function start(){
  if(work.current)return;
  setCleanupWarning('');
  setNotice('');
  setAnnouncement('');
  setPhase('checking');
  const input=document.getElementById('prompt') as HTMLTextAreaElement|null;
  const job:Job={
   controller:new AbortController(),initial:drafts.get(sessionId)??'',
   selection:input?[input.selectionStart,input.selectionEnd]:undefined,
   limited:false,transcribing:false,
  };
  work.current=job;
  try{
   const summary=await dictation.summary(job.controller.signal);
   if(work.current!==job)return;
   if(summary.active){cancel(dictationMessage('dictation-busy'));return;}
   if(!summary.enabled||!summary.available){cancel('');onSettings();return;}
   setPhase('permission');
   job.capture=await startCapture(job.controller.signal,()=>{
    job.limited=true;
    if(work.current===job&&!job.transcribing){
     job.preview?.stop();setPreview('');
     setPhase('retained');
     setNotice('Recording limit reached.');
    }
   },(level,elapsed)=>{
    if(!job.transcribing)void job.preview?.update(elapsed);
    if(work.current===job&&meter.current)gsap.to(meter.current,{scaleX:Math.min(1,level*5),duration:reducedMotion()?0:.1,overwrite:true});
   },()=>{
    if(work.current===job)cancel('Microphone interrupted. Your draft is kept.');
   });
   if(work.current!==job){job.capture.cancel();return;}
   if(!job.limited&&livePreviewEnabled())job.preview=livePreview(job.capture,setPreview,()=>setCleanupWarning(dictationMessage('dictation-unsafe-path')));
   setLimitSeconds(job.capture.limitSeconds);
   setPhase(job.limited?'retained':'recording');
  }catch(error){
   if(work.current===job)cancel(error instanceof DOMException&&error.name==='NotAllowedError'
    ?'Microphone permission was denied. Allow it in your browser and try again.'
    :dictationMessage(error));
  }
 }
 async function stop(){const job=work.current;if(!job?.capture||job.transcribing)return;job.transcribing=true;setPhase('transcribing');
  try{
   const drainUntil=job.preview?.stop()??0;
   setPreview('');
   const wav=await job.capture.stop();
   if(work.current!==job)return;
   const result=await transcribeFinal(job.controller.signal,wav,drainUntil);
   if(work.current!==job)return;
   if(result.code==='dictation-unsafe-path')setCleanupWarning(dictationMessage(result.code));
   const current=drafts.get(sessionId)??'';
   const {draft,caret}=insertDictation(current,job.initial,job.selection,result.text);
   if(caret!==undefined){
    drafts.set(sessionId,draft);
    insertion.current={draft,caret};
   }
   job.capture.cancel();
   work.current=undefined;
   setPhase('idle');
   setNotice(caret===undefined?'No speech detected. Try again.':'');
   setAnnouncement(caret===undefined?'':'Dictation added to your draft.');
  }catch(error){
   if(work.current!==job)return;
   if(error instanceof Error&&error.message==='dictation-unsafe-path'){
    setCleanupWarning(dictationMessage(error));
    cancel('');
   }else{
    if(error instanceof CleanupFailure)setCleanupWarning(dictationMessage('dictation-unsafe-path'));
    cancel(dictationMessage(error));
   }
  }
 }
 if(!captureAvailable())return null;
 return <div className="dictation-control" ref={surface} onKeyDown={e=>{if(e.key==='Escape'&&work.current){e.preventDefault();e.stopPropagation();restoreFocus.current=true;cancel();}}}>
  {phase!=='retained'&&<button ref={startButton} hidden={phase==='recording'} type="button" className="quiet" aria-label="Start dictation" disabled={disabled||phase==='checking'||phase==='permission'||phase==='transcribing'} onClick={()=>void start()}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10v2a7 7 0 0 0 14 0v-2M12 19v3m-4 0h8"/></svg></button>}
  {phase==='recording'&&cleanupWarning&&<div className="dictation-preview" role="alert">{cleanupWarning}</div>}
  {phase==='recording'&&preview&&<div className="dictation-preview" data-testid="dictation-preview" role="status"><strong>Provisional preview</strong><div ref={previewText}>{preview}</div></div>}
  <span className="sr-only" role="status">{announcement}</span>
  {(phase!=='idle'||notice||cleanupWarning)&&<div ref={status} className={`dictation-status${phase==='recording'?' dictation-recording':''}`} role="status">
   {phase==='recording'&&<><span className="dictation-recording-dot" aria-hidden="true"/><span className="dictation-recording-label">Recording</span><span className="dictation-meter" aria-hidden="true"><span ref={meter}/></span></>}
   <span className="dictation-time">{phase==='idle'||phase==='retained'?notice:phase==='recording'?`${Math.floor(seconds/60)}:${String(seconds%60).padStart(2,'0')}${seconds>=limitSeconds*.9?' · Stop soon':''}`:phase==='checking'?'Checking Handy…':phase==='permission'?'Opening microphone…':'Transcribing on host…'}</span>
   {phase==='recording'&&<button ref={stopButton} type="button" className="dictation-stop" aria-label="Stop dictation" title="Stop recording and transcribe" onClick={()=>void stop()}><svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor"/></svg></button>}
   {phase!=='recording'&&cleanupWarning&&<span role="alert">{cleanupWarning}</span>}
   {phase==='retained'&&<button type="button" className="quiet" aria-label="Transcribe recording" onClick={()=>void stop()}>Transcribe</button>}
   {phase!=='idle'?<button type="button" className="quiet" onClick={()=>{restoreFocus.current=true;cancel();}}>Cancel</button>:<button type="button" className="quiet" onClick={onSettings}>Dictation settings</button>}
  </div>}

 </div>;
}
