import {useEffect,useLayoutEffect,useRef,useState,type RefObject} from 'react';
import {request,type Workspace} from './api';
import type {useOriginalHistory} from './history';
import type {ContentMode} from './preferences';

const safeSession=(id:unknown):id is string=>typeof id==='string'&&/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(id)&&!id.includes('..');

type SessionLinksOptions={
 connected:boolean;
 w:Workspace|undefined;
 original:Pick<ReturnType<typeof useOriginalHistory>,'selection'|'projects'>;
 selected:string;
 selectionEpoch:RefObject<number>;
 sending:RefObject<boolean>;
 sessionDialog:'new'|'assignments'|'transition'|null;
 narrow:boolean;
 contentMode:ContentMode;
 settingsOpen:boolean;
 nav:boolean;
 choose:(workspace:Workspace,id:string)=>boolean;
 selectHistory:(value:{project:string;session:string},leadRunner?:string)=>Promise<void>;
 setError:(message:string)=>void;
 setGlobalTerminals:(open:boolean)=>void;
 setSettingsOpen:(open:boolean)=>void;
 setNav:(open:boolean)=>void;
 setTab:(tab:string)=>void;
 setContentMode:(mode:ContentMode)=>void;
};

export function useSessionLinks({
 connected,w,original,selected,selectionEpoch,sending,sessionDialog,narrow,contentMode,settingsOpen,nav,
 choose,selectHistory,setError,setGlobalTerminals,setSettingsOpen,setNav,setTab,setContentMode,
}:SessionLinksOptions){
 const deepLinkHandled=useRef(false);
 useEffect(()=>{
  if(!connected||!w||deepLinkHandled.current)return;
  const id=new URL(location.href).searchParams.get('session');
  if(!id||!safeSession(id))return;
  let cancelled=false;const epoch=selectionEpoch.current;
  if(w.sessions.some(s=>s.id===id)){deepLinkHandled.current=choose(w,id);return;}
  if(!original.projects.length)return;
  deepLinkHandled.current=true;
  void request('GET',`/api/history/sessions/${encodeURIComponent(id)}?limit=1`).then(v=>{
   const summary=(v as {summary:{projectId:string;members?:{lead?:{runnerId?:string}}}}).summary;
   if(!cancelled&&selectionEpoch.current===epoch&&original.projects.some(p=>p.projectId===summary.projectId))void selectHistory({project:summary.projectId,session:id},summary.members?.lead?.runnerId);
  }).catch(e=>{if(!cancelled&&selectionEpoch.current===epoch)setError(String(e));});
  return()=>{cancelled=true;};
 },[connected,w?.host_id,original.projects]);
 // Acknowledge only after React has committed a visible conversation. The epoch
 // also covers repeated requests for the currently selected session.
 const workerNavigation=useRef<{epoch:number;session:string;reply?:string;port?:MessagePort}|undefined>(undefined);
 const [,renderNavigation]=useState(0);
 useLayoutEffect(()=>{
  const pending=workerNavigation.current;if(!pending)return;
  workerNavigation.current=undefined;
  const visible=original.selection?.session||selected;
  if(pending.epoch===selectionEpoch.current&&visible===pending.session&&!settingsOpen&&!nav&&!sessionDialog&&true){if(pending.reply){const url=new URL(location.href);url.searchParams.set('reply',pending.reply);history.replaceState(null,'',url.pathname+url.search);}pending.port?.postMessage({opened:true});}
 });
 useEffect(()=>{
  if(!('serviceWorker' in navigator))return;
  const listener=(event:MessageEvent)=>{
   if(event.data?.type==='deck.open-terminals'&&connected){setGlobalTerminals(true);setSettingsOpen(false);setNav(false);return;}
   const id=event.data?.sessionId;
   if(event.data?.type!=='deck.open-session'||!safeSession(id)||!w||!connected)return;
   const epoch=++selectionEpoch.current;
   if(sending.current||sessionDialog)return;
   const reveal=()=>{setSettingsOpen(false);setNav(false);if(narrow)setTab('conversation');else if(contentMode==='workspace')setContentMode('both');workerNavigation.current={epoch:selectionEpoch.current,session:id,reply:typeof event.data.replyId==='string'&&/^reply-[1-9][0-9]*-[1-9][0-9]*$/.test(event.data.replyId)&&event.data.replyId.length<=48?event.data.replyId:undefined,port:event.ports[0]};renderNavigation(v=>v+1);};
   if(w.sessions.some(s=>s.id===id)){if(choose(w,id))reveal();return;}
   void request('GET',`/api/history/sessions/${encodeURIComponent(id)}?limit=1`).then(v=>{
    const summary=(v as {summary:{projectId:string;members?:{lead?:{runnerId?:string}}}}).summary;
    if(selectionEpoch.current!==epoch||sending.current||!original.projects.some(p=>p.projectId===summary.projectId))return;
    void selectHistory({project:summary.projectId,session:id},summary.members?.lead?.runnerId);reveal();
   }).catch(()=>{});
  };
  navigator.serviceWorker.addEventListener('message',listener);
  return()=>navigator.serviceWorker.removeEventListener('message',listener);
 },[connected,w,original.projects,sessionDialog,narrow,contentMode]);
 useEffect(()=>{
  const id=original.selection?.session||selected;
  const viewed=()=>{if(id&&safeSession(id)&&document.visibilityState==='visible'&&document.hasFocus())navigator.serviceWorker?.controller?.postMessage({type:'deck.session-viewed',sessionId:id});};viewed();
  addEventListener('focus',viewed);document.addEventListener('visibilitychange',viewed);
  return()=>{removeEventListener('focus',viewed);document.removeEventListener('visibilitychange',viewed);};
 },[original.selection?.session,selected]);

 return function clearPendingNavigation(){
  workerNavigation.current=undefined;
 };
}
