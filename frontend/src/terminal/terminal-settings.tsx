import React, {useEffect, useState} from 'react';
import {getTerminalConfig, HttpError, setTerminalConfig, terminalBusyCount} from '../api';

export function TerminalSettings(){
 const [enabled,setEnabled]=useState(false);
 const [access,setAccess]=useState<'loading'|'local'|'remote'|'unavailable'>('loading');
 const [saving,setSaving]=useState(false);
 const [error,setError]=useState('');
 useEffect(()=>{
  const abort=new AbortController();
  void getTerminalConfig(abort.signal).then(value=>{
   setEnabled((value as {enabled:boolean}).enabled);
   setAccess('local');
  }).catch(error=>{
   if(abort.signal.aborted)return;
   setAccess(error instanceof HttpError && error.status===403?'remote':'unavailable');
  });
  return ()=>abort.abort();
 },[]);
 async function change(next:boolean){
  setSaving(true);
  setError('');
  try{
   try{
    await setTerminalConfig(next);
   }catch(error){
    const count=terminalBusyCount(error);
    if(next||!count)throw error;
    const work=count===1?'One terminal has work in progress.':count+' terminals have work in progress.';
    if(!window.confirm(work+' Turning off web terminals closes all shells and ends that work. Turn off web terminals?'))return;
    await setTerminalConfig(false,true);
   }
   setEnabled(next);
  }catch(e){setError((e as Error).message);}
  finally{setSaving(false);}
 }
 return <div className="settings-card" data-setting-id="web-terminals"><div className="settings-row">
  <div><h3>Web terminals</h3>
   <p>Open interactive shells from this computer and paired Tailscale Serve devices.</p>
   {access==='remote'&&<p>Open Settings on the Deck host to change terminal access.</p>}
   {access==='loading'&&<p role="status">Checking terminal settings…</p>}
   {access==='unavailable'&&<p role="status">Terminal settings are unavailable.</p>}
   {error&&<p role="alert" className="error">{error}</p>}
  </div>
  <label><input type="checkbox" checked={enabled} disabled={access!=='local'||saving}
   onChange={event=>void change(event.target.checked)}/> Enable web terminals</label>
 </div></div>;
}
