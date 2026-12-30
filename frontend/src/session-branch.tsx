import React,{useEffect,useRef,useState} from 'react';
import {request} from './api';
export function SessionBranch({session,working}:{session:string;working:boolean}){
 const [branch,setBranch]=useState<{session:string;name:string}>();
 const refresh=useRef<(()=>void)|undefined>(undefined);
 useEffect(()=>{
  setBranch(undefined);
  if(!session)return;
  let generation=0,controller:AbortController|undefined;
  let pendingActivity=false;
  const update=()=>{
   if(controller)return;
   const current=++generation;
   controller=new AbortController();
   void request('GET',`/api/sessions/${encodeURIComponent(session)}/git-identity`,undefined,controller.signal).then(value=>{
    if(current!==generation||!value||typeof value!=='object'||Array.isArray(value))return;
    const name='currentBranch' in value?value.currentBranch:null;
    if(name===null||name==='')setBranch(undefined);
    else if(typeof name==='string')setBranch(previous=>previous?.name===name?previous:{session,name});
   }).catch(()=>{
    // Keep the last known branch until Git identity is available again.
   }).finally(()=>{
    if(current!==generation)return;
    controller=undefined;
    if(pendingActivity){pendingActivity=false;update();}
   });
  };
  refresh.current=()=>{
   if(controller)pendingActivity=true;
   else update();
  };
  const poll=()=>{if(document.visibilityState==='visible')update();};
  const timer=window.setInterval(poll,5000);
  window.addEventListener('focus',update);
  document.addEventListener('visibilitychange',poll);
  return()=>{
   ++generation;
   controller?.abort();
   refresh.current=undefined;
   window.clearInterval(timer);
   window.removeEventListener('focus',update);
   document.removeEventListener('visibilitychange',poll);
  };
 },[session]);
 useEffect(()=>{refresh.current?.();},[session,working]);
 return branch?.session===session?<span className="session-branch" title={branch.name} aria-label={`Current branch: ${branch.name}`}><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.25" aria-hidden="true"><circle cx="4" cy="3" r="1.75"/><circle cx="4" cy="13" r="1.75"/><circle cx="12" cy="3" r="1.75"/><path d="M4 4.75v6.5M12 4.75V6a4 4 0 0 1-4 4H4"/></svg><span>{branch.name}</span></span>:null;
}
