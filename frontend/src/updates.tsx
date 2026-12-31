import React,{useEffect,useRef,useState} from 'react';
import {HttpError,requestUpdate,updateStatus,terminalBusyCount,terminalRestartMessage,type UpdateAction,type UpdateStatus} from './api';

export function useUpdates(){
 const [status,setStatus]=useState<UpdateStatus>();
 const [error,setError]=useState('');
 const [pending,setPending]=useState<UpdateAction>();
 const [refresh,setRefresh]=useState(0);
 const inFlight=useRef<UpdateAction|undefined>(undefined);
 const previous=useRef<UpdateStatus|undefined>(undefined);
 const restart=useRef<{boot:string;started:number}|undefined>(undefined);

 useEffect(()=>{
  const controller=new AbortController();
  let timer:ReturnType<typeof setTimeout>;
  async function poll(){
   try{
    const next=await updateStatus(AbortSignal.any([controller.signal,AbortSignal.timeout(5000)]));
    if(controller.signal.aborted)return;
    if(previous.current&&previous.current.build_id!==next.build_id){
     window.location.reload();
     return;
    }
    previous.current=next;
    setStatus(next);
    if(restart.current&&next.boot_id!==restart.current.boot){
     restart.current=undefined;
     inFlight.current=undefined;
     setPending(undefined);
     setError('');
    }
   }catch(e){
    if(controller.signal.aborted)return;
    if(e instanceof HttpError&&e.status===404)setStatus(undefined);
   }
   if(restart.current&&Date.now()-restart.current.started>45000){
    restart.current=undefined;
    inFlight.current=undefined;
    setPending(undefined);
    setError('Deck is taking longer to reconnect. Check the host with deck status.');
   }
   if(!controller.signal.aborted)timer=setTimeout(poll,restart.current?500:3000);
  }
  void poll();
  return ()=>{controller.abort();clearTimeout(timer);};
 },[refresh]);

 async function act(action:UpdateAction,force=false){
  if(inFlight.current)return;
  const boot=previous.current?.boot_id;
  if(action==='activate'&&!boot)return;
  inFlight.current=action;
  setPending(action);
  setError('');
  try{
   await requestUpdate(action,force);
   if(action==='activate'&&boot)restart.current={boot,started:Date.now()};
  }catch(e){
   if(action==='activate'&&boot&&!(e instanceof HttpError)){
    restart.current={boot,started:Date.now()};
   }else{
    const count=terminalBusyCount(e);
    if(count)setStatus(previous=>previous&&{...previous,busyTerminals:count});
    setError((e as Error).message);
   }
  }finally{
   if(!restart.current){
    inFlight.current=undefined;
    setPending(undefined);
   }
   setRefresh(value=>value+1);
  }
 }
 return {status,error,pending,act};
}

export function UpdateIndicator({status,onOpen}:{status?:UpdateStatus;onOpen:()=>void}){
 const label=status?.status==='activating'?'Restarting Deck…'
  :status?.status==='failed'?'Update failed'
  :status?.staged?'Update ready':status?.available?'Update available':undefined;
 return label?<button type="button" className="quiet update-indicator" onClick={onOpen}>{label}</button>:null;
}

type UpdateSettingsProps={
 status?:UpdateStatus;error?:string;pending?:UpdateAction;act:(action:UpdateAction,force?:boolean)=>void;
 sessionNames?:ReadonlyMap<string,string>;
};

export function UpdateSettings({status,error,pending,act,sessionNames}:UpdateSettingsProps){
 const busyTerminals=status?.busyTerminals??0;
 const working=!!pending||status?.status==='checking'||status?.status==='downloading'||status?.status==='activating';
 const message=pending==='activate'||status?.status==='activating'?'Restarting Deck. Waiting to reconnect…'
  :status?.status==='checking'?'Checking for updates…'
  :status?.status==='downloading'?'Downloading and verifying the update…'
  :status?.deferred?'Restart deferred. Use Update ready in the header or Restart now here when you are ready.'
  :status?.status==='up_to_date'&&status.configured?'Deck is up to date.'
  :status&&!status.configured?'This installation has no signed update feed configured.'
  :undefined;
 return <div className="settings-card" data-setting-id="deck-updates">
  <div className="settings-row"><div>
   <h3>Deck updates</h3>
   {status?<p>Running {status.version} <small title={status.build_id}>· Build {status.build_id.slice(0,8)}</small></p>:<p>Update status is unavailable.</p>}
   {status?.staged?<p>Ready to install {status.staged.version}</p>:status?.available?<p>Version {status.available.version} is available.</p>:null}
   {message&&<p role="status">{message}</p>}
   {(error||status?.last_error)&&<p role="alert" className="error">{error||status?.last_error}</p>}
   {status?.recovery&&<p>{status.recovery}</p>}
   {status?.staged&&busyTerminals>0&&<p role="status">{terminalRestartMessage(busyTerminals)}</p>}
   {status?.staged&&status.busy&&<div><p>Restart is available when active work finishes.</p>
    {!!status.busy_sessions.length&&<ul aria-label="Busy sessions">{status.busy_sessions.map(id=><li key={id}>{sessionNames?.get(id)||id}</li>)}</ul>}
   </div>}
  </div></div>
  <div className="dialog-actions">
   <button type="button" className="quiet" disabled={working||!status?.configured} onClick={()=>act('check')}>Check for updates</button>
   {status?.available&&status.available.build_id!==status.staged?.build_id&&
    <button type="button" disabled={working||!status.configured} onClick={()=>act('stage')}>Download update</button>}
   {status?.staged&&<><button type="button" className="quiet" disabled={working||status.deferred} onClick={()=>act('defer')}>Later</button>
    <button type="button" disabled={working||status.busy||!status.configured} onClick={()=>{
     if(!busyTerminals||window.confirm(terminalRestartMessage(busyTerminals)+' Force restart?'))act('activate',busyTerminals>0);
    }}>{busyTerminals?'Force restart':'Restart now'}</button></>}
  </div>
 </div>;
}
