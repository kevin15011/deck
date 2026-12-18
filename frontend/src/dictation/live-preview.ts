import {CleanupFailure,dictation,HostBusy} from './contract';
import type {Capture} from './capture';

const preference='deck.handy.livePreview';
let temporary:boolean|undefined;
export function livePreviewEnabled(){
 if(temporary!==undefined)return temporary;
 try{return localStorage.getItem(preference)!=='off';}catch{return true;}
}
export function saveLivePreview(enabled:boolean){
 try{localStorage.setItem(preference,enabled?'on':'off');temporary=undefined;}
 catch{temporary=enabled;}
}

// Schedule from captured audio so a stalled microphone cannot repeat a snapshot.
export function livePreview(capture:Capture,show:(text:string)=>void,warnCleanup:()=>void){
 const controller=new AbortController();
 const {signal}=controller;
 let next=3,latest=0,uploading=false,drainUntil=0;
 let timeout:ReturnType<typeof setTimeout>|undefined;
 function stop(){
  clearTimeout(timeout);
  if(uploading&&!signal.aborted)drainUntil=performance.now()+1200;
  controller.abort();
  return drainUntil;
 }
 async function update(seconds:number){
  latest=seconds;
  if(signal.aborted||seconds<next)return;
  next=Infinity;
  const start=performance.now();
  timeout=setTimeout(()=>{if(!signal.aborted){stop();show('');}},5000);
  try{
   const wav=await capture.recent(signal);
   if(signal.aborted)return;
   if(wav){
    uploading=true;
    const result=await dictation.transcribe(signal,wav);
    uploading=false;
    if(signal.aborted)return;
    if(result.code==='dictation-unsafe-path')throw Error(result.code);
    if(performance.now()-start>=5000)throw Error('dictation-timeout');
    show(result.text.trim());
   }else show('');
   const elapsedSeconds=(performance.now()-start)/1000;
   next=latest+Math.max(2,2*elapsedSeconds);
  }catch(error){
   if(signal.aborted)return;
   uploading=false;
   stop();
   show('');
   if(error instanceof CleanupFailure||(error instanceof Error&&error.message==='dictation-unsafe-path'))warnCleanup();
  }finally{clearTimeout(timeout);}
 }
 return {update,stop};
}

export async function transcribeFinal(signal:AbortSignal,wav:Uint8Array,drainUntil:number){
 for(let delay=100;;delay=Math.min(delay*2,300)){
  signal.throwIfAborted();
  try{return await dictation.transcribe(signal,wav);}
  catch(error){
   if(!(error instanceof HostBusy)||performance.now()+delay>=drainUntil)throw error;
   await new Promise(resolve=>setTimeout(resolve,delay));
   if(performance.now()>=drainUntil)throw error;
  }
 }
}
