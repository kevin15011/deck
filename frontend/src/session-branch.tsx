import React,{useEffect,useRef,useState} from 'react';
import {request} from './api';
export function SessionBranch({session,working}:{session:string;working:boolean}){
 const [branch,setBranch]=useState<{session:string;name:string}>();
 const refresh=useRef<(()=>void)|undefined>(undefined);
 useEffect(()=>{
  setBranch(undefined);
  if(!session)return;
  let generation=0,controller:AbortController|undefined;
  const update=(force=false)=>{
   if(!force&&controller)return;
   controller?.abort();
   const current=++generation;
   controller=new AbortController();
   const signal=AbortSignal.any([controller.signal,AbortSignal.timeout(5000)]);
   void request('GET',`/api/sessions/${encodeURIComponent(session)}/git-identity`,undefined,signal).then(value=>{
    if(current!==generation||!value||typeof value!=='object'||Array.isArray(value))return;
    const name='currentBranch' in value?value.currentBranch:null;
    if(name===null||name==='')setBranch(undefined);
    else if(typeof name==='string')setBranch(previous=>previous?.name===name?previous:{session,name});
   }).catch(()=>{
    // Keep the last known branch until Git identity is available again.
   }).finally(()=>{
    if(current!==generation)return;
    controller=undefined;
   });
  };
  refresh.current=()=>update(true);
  const poll=()=>{if(document.visibilityState==='visible')update(false);};
  const visible=()=>{if(document.visibilityState==='visible')update(true);};
  const focus=()=>update(true);
  const timer=window.setInterval(poll,5000);
  window.addEventListener('focus',focus);
  document.addEventListener('visibilitychange',visible);
  return()=>{
   ++generation;
   controller?.abort();
   refresh.current=undefined;
   window.clearInterval(timer);
   window.removeEventListener('focus',focus);
   document.removeEventListener('visibilitychange',visible);
  };
 },[session]);
 useEffect(()=>{refresh.current?.();},[session,working]);
 return branch?.session===session?<span className="session-branch" title={branch.name} aria-label={`Current branch: ${branch.name}`}><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.25" aria-hidden="true"><circle cx="4" cy="3" r="1.75"/><circle cx="4" cy="13" r="1.75"/><circle cx="12" cy="3" r="1.75"/><path d="M4 4.75v6.5M12 4.75V6a4 4 0 0 1-4 4H4"/></svg><span>{branch.name}</span></span>:null;
}
