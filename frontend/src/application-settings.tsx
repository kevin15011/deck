import React,{useEffect,useId,useLayoutEffect,useRef,useState} from 'react';
import {API,hostRequest,HttpError,terminalBusyCount,terminalRestartMessage} from './api';

interface RestartStatus { generation:string; available:boolean; busy:boolean; busySessions?:number; busyTerminals?:number; restarting?:boolean }
const endpoint='/api/application/restart';

export function ApplicationSettings(){
 const [status,setStatus]=useState<RestartStatus>();
 const [pending,setPending]=useState<string>();
 const [confirmation,setConfirmation]=useState<string>();
 const [error,setError]=useState(''),[connectionError,setConnectionError]=useState('');
 const dialog=useRef<HTMLDialogElement>(null);
 const submitting=useRef(false);
 const headingId=useId(),descriptionId=useId();
 const force=!!status&&(status.busy||!!status.busyTerminals);
 const unavailable=status&&!status.available?'Restart is unavailable for this host.':!status?'Checking application status…':'';
 const eligible=!!status?.available&&!pending&&!status.restarting;
 const changed=!!status&&status.generation!==confirmation;
 const canConfirm=eligible&&confirmation!==undefined&&!changed;
 useLayoutEffect(()=>{
  const node=dialog.current;
  if(confirmation!==undefined)node?.showModal();
  else node?.close();
 },[confirmation]);
 useEffect(()=>{
  let live=true;
  let timer:ReturnType<typeof setTimeout>;
  let controller:AbortController|undefined;
  const started=Date.now();
  async function refresh(){
   controller=new AbortController();
   const signal=controller.signal;
   const timeout=setTimeout(()=>controller?.abort(),3000);
   try{
    const next=await hostRequest('GET',endpoint,undefined,signal) as RestartStatus;
    if(!live)return;
    if(typeof next.generation!=='string'||typeof next.busy!=='boolean'||typeof next.available!=='boolean')throw Error('Invalid application status.');
    if(pending&&pending!==next.generation){window.location.reload();return;}
    setStatus(next);setConnectionError('');
    if(pending&&Date.now()-started>30000){
     if(next.restarting===false&&!submitting.current){
      setPending(undefined);setError('Deck is still running on the previous version. Try restarting again.');
     }else setConnectionError('Still waiting for Deck. Check the host with deck status.');
    }
   }catch(e){
    if(live){
     setStatus(undefined);
     if(!pending)setConnectionError(signal.aborted?'Deck did not respond. Retrying application status…':(e as Error).message);
     else if(Date.now()-started>30000)setConnectionError('Still waiting for Deck. Check the host with deck status.');
    }
   }finally{clearTimeout(timeout);}
   if(live)timer=setTimeout(refresh,pending?500:3000);
  }
  void refresh();
  return ()=>{live=false;controller?.abort();clearTimeout(timer);};
 },[pending]);
 async function restart(){
  if(!canConfirm||submitting.current)return;
  submitting.current=true;
  setConfirmation(undefined);
  setError('');setPending(confirmation);
  try{
   await hostRequest('POST',endpoint,{api:API,generation:confirmation,force},AbortSignal.timeout(8000));
  }catch(e){
   // A lost response can still mean the host accepted the restart. Poll the
   // generation until it changes or the same host confirms it is available.
   if(!(e instanceof HttpError))return;
   setPending(undefined);
   const count=terminalBusyCount(e);
   const problem=e.problem as {code?:string;busy?:boolean;busySessions?:number;busyTerminals?:number}|undefined;
   if(problem?.code==='restart_busy'&&problem.busy===true){
    setStatus(previous=>previous&&{...previous,busy:true,busySessions:problem.busySessions,busyTerminals:problem.busyTerminals});
    setConfirmation(confirmation);
   }else if(count){
    setStatus(previous=>previous&&{...previous,busyTerminals:count});
    setConfirmation(confirmation);
   }else setError(e.message);
  }finally{submitting.current=false;}
 }
 return <div className="settings-card" data-setting-id="restart-deck"><div className="settings-row"><div><h3>Restart Deck</h3>
  <p>Restart the daemon to load the installed version of Deck.</p>
  <p role="status">{pending||status?.restarting?'Restarting Deck. Waiting to reconnect…':unavailable}</p>
  {(error||connectionError)&&<p role="alert" className="error">{error||connectionError}</p>}
 </div><button type="button" className="quiet" disabled={!eligible} onClick={()=>setConfirmation(status?.generation)}>{force?'Force restart':'Restart Deck'}</button></div>
  <dialog ref={dialog} className="workspace-dialog install-dialog" aria-labelledby={headingId} aria-describedby={descriptionId}
   onCancel={event=>{event.preventDefault();event.stopPropagation();setConfirmation(undefined);}}>
   <h3 id={headingId}>{force?'Force restart Deck?':'Restart Deck?'}</h3>
   <p id={descriptionId}>Deck will briefly disconnect while it restarts and loads the installed version.</p>
   {status?.busy&&<p role="alert">Restarting interrupts running turns, subagents, and other active operations. {status.busySessions? `Running or queued work affects ${status.busySessions} ${status.busySessions===1?'conversation':'conversations'}. `:''}Deck keeps queued messages, partial replies, and recorded decisions. Interrupted turns will not be sent again.</p>}
   {!!status?.busyTerminals&&<p role="alert">{terminalRestartMessage(status.busyTerminals)}</p>}
   <p role="status">{changed?'Deck has changed. Cancel and open a new confirmation.':connectionError||unavailable}</p>
   <div className="dialog-actions">
    <button type="button" onClick={()=>setConfirmation(undefined)}>Cancel</button>
    <button type="button" disabled={!canConfirm} onClick={()=>void restart()}>{force?'Force restart':'Restart Deck'}</button>
   </div>
  </dialog>
 </div>;
}
