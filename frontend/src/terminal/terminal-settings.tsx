import React, {useEffect, useState} from 'react';
import {hostRequest, HttpError} from '../api';

const path = '/api/terminals/config';
function isTerminalConfigError(error:unknown) {
 return error instanceof HttpError && error.status===503
  && (error.problem as {code?:unknown}|null)?.code==='terminal-config';
}

// Mounted only when terminal inventory fails. A remote device or an unrelated
// failure must never offer to rewrite the host's legacy preference.
export function TerminalRepair({message,onRepaired}:{message:string;onRepaired:()=>void}) {
 const [access,setAccess]=useState<'checking'|'repair'|'unavailable'|'repaired'>('checking');
 const [saving,setSaving]=useState(false);
 const [error,setError]=useState('');
 useEffect(()=>{
  const abort=new AbortController();
  void hostRequest('GET',path,undefined,abort.signal).then(()=>{
   if(!abort.signal.aborted)setAccess('unavailable');
  }).catch(error=>{
   if(!abort.signal.aborted)setAccess(isTerminalConfigError(error)?'repair':'unavailable');
  });
  return ()=>abort.abort();
 },[]);
 async function repair(){
  if(saving)return;
  setSaving(true);
  setError('');
  try{
   const response=await hostRequest('PUT',path,{enabled:true,repair:true});
   if((response as {enabled?:boolean}|null)?.enabled!==true)throw Error('Could not confirm terminal repair.');
   setAccess('repaired');
   onRepaired();
  }catch(e){
   setError(isTerminalConfigError(e)
    ?'On the Deck host, check terminal-config.json in the state directory. Fix any directory or permission issues, then retry.'
    :(e as Error).message);
  }finally{setSaving(false);}
 }
 return <div className="terminal-notice">
  <p role="status">{access==='checking'?'Checking terminal access…':access==='repaired'?'Terminal access restored.':
    access==='repair'?'The terminal preference is unreadable. Repair replaces the damaged file or symbolic link and restores access for this host and eligible paired devices.':message}</p>
  {access==='repair'&&<button type="button" className="quiet" disabled={saving} onClick={()=>void repair()}>Repair terminal access</button>}
  {error&&<p role="alert" className="error">{error}</p>}
 </div>;
}
