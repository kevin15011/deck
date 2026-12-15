import React,{useEffect,useState} from 'react';

export function retryState(context:unknown){
 if(!context||typeof context!=='object'||!('provider_retry' in context))return;
 const retry=context.provider_retry;
 if(!retry||typeof retry!=='object'||!('runner' in retry))return;
 const runner=retry.runner==='codex'?'Codex':retry.runner==='claude'?'Claude':null;
 if(!runner)return;
 const status='http_status' in retry&&typeof retry.http_status==='number'?retry.http_status:null;
 const deadline='retry_at_ms' in retry&&typeof retry.retry_at_ms==='number'&&
  Number.isSafeInteger(retry.retry_at_ms)&&retry.retry_at_ms>=0&&retry.retry_at_ms<=8640000000000000
  ?retry.retry_at_ms:null;
 return {runner,status,deadline};
}

export function ProviderRetry({context,awaitingCodexOutput=false,acknowledgedMs,firstActivityMs}:{
 context:unknown; awaitingCodexOutput?:boolean; acknowledgedMs?:number|null; firstActivityMs?:number;
}){
 const silenceDelay=30_000;
 const retry=retryState(context);
 const [waiting,setWaiting]=useState(false);
 const watchSilence=awaitingCodexOutput&&firstActivityMs==null&&!retry;
 const deadline=acknowledgedMs==null?null:acknowledgedMs+silenceDelay;
 useEffect(()=>{
  setWaiting(false);
  if(!watchSilence)return;
  const timer=setTimeout(()=>setWaiting(true),deadline===null?silenceDelay:Math.max(0,deadline-Date.now()));
  return()=>clearTimeout(timer);
 },[watchSilence,deadline]);
 if(!retry)return watchSilence&&(waiting||(deadline!==null&&deadline<=Date.now()))?<p role="status" className="activity-meta">Still waiting for Codex to respond. You can wait or cancel.</p>:null;
 const reason=retry.status===429?'The provider rate-limited this turn (HTTP 429).':
  retry.status?`The provider returned HTTP ${retry.status}.`:`${retry.runner} reported a temporary provider error.`;
 const time=retry.deadline!==null?` at about ${new Date(retry.deadline).toLocaleTimeString()}`:'';
 return <p role="status" className="activity-meta">{reason} {retry.runner} will retry automatically{time}. You can wait or cancel.</p>;
}
