import React,{useEffect,useId,useState} from 'react';
import {API,hostRequest} from './api';
const modes = [
 {id:'teacher',label:'Explanatory',description:'Explains what the Lead is doing and why, with enough context to follow decisions.'},
 {id:'pragmatic',label:'Pragmatic',description:'A direct account of work, decisions, results and limitations.'},
 {id:'extreme_saver',label:'Essential',description:'Only the outcome, essential caveats and required action.'},
] as const;
function parse(value:unknown):Mode { const v=value as {api?:number;mode?:unknown}|null;if(!v||v.api!==API||!modes.some(m=>m.id===v.mode))throw Error('Invalid Lead personality');return v.mode as Mode; }
type Mode = typeof modes[number]['id'];
export function LeadPersonality(){
 const id=useId(),[mode,setMode]=useState<Mode>(),[busy,setBusy]=useState(false),[error,setError]=useState<string>();
 useEffect(()=>{let live=true;hostRequest('GET','/api/lead/personality').then(v=>{if(live)setMode(parse(v));}).catch(e=>{if(live)setError(e.message);});return()=>{live=false;};},[]);
 async function change(next:Mode){const previous=mode;setMode(next);setBusy(true);setError(undefined);try{const v=await hostRequest('POST','/api/lead/personality',{api:API,mode:next});setMode(parse(v));}catch(e){setMode(previous);setError((e as Error).message);}finally{setBusy(false);}}
 return <section className="settings-card" data-setting-id="lead-personality"><h3 id={id}>Lead personality</h3><p>Choose how the Lead communicates with you. Applies from the next turn. All modes preserve approvals, risks and blockers.</p><fieldset aria-labelledby={id} disabled={!mode||busy}>{modes.map(m=><label key={m.id} style={{display:'block'}}><input type="radio" name={id} value={m.id} checked={mode===m.id} onChange={()=>void change(m.id)} aria-describedby={`${id}-${m.id}`}/>{m.label}<p id={`${id}-${m.id}`}>{m.description}</p></label>)}</fieldset>{busy&&<p role="status">Saving…</p>}{error&&<p role="alert">{error}</p>}</section>;
}

const limits=[1,2,3,4,5,6];
function parseLimit(value:unknown){
 const v=value as {api:number;lead:number}|null;
 if(v?.api!==API||!limits.includes(v.lead))throw Error('Invalid main session limit');
 return v.lead;
}
export function MainSessionLimit(){
 const [lead,setLead]=useState<number>(),[busy,setBusy]=useState(false),[error,setError]=useState<string>();
 useEffect(()=>{
  const controller=new AbortController();
  void hostRequest('GET','/api/lead/limit',undefined,controller.signal).then(parseLimit).then(setLead)
   .catch(e=>{if(!controller.signal.aborted)setError(e.message);});
  return ()=>controller.abort();
 },[]);
 async function change(next:number){
  setBusy(true);setError(undefined);
  try{setLead(parseLimit(await hostRequest('POST','/api/lead/limit',{api:API,lead:next})));}
  catch(e){setError((e as Error).message);}
  finally{setBusy(false);}
 }
 return <section className="settings-card" data-setting-id="main-session-limit">
  <label>Main sessions at once <select disabled={!lead||busy} value={lead??''} onChange={e=>void change(Number(e.target.value))}>
   {!lead&&<option value="">—</option>}
   {limits.map(n=><option key={n}>{n}</option>)}
  </select></label>
  <p>Across all projects, one place is kept for you. With a limit of 1, Forge waits. Lowering the limit leaves running sessions alone.</p>
  {busy&&<p role="status">Saving…</p>}{error&&<p role="alert">{error}</p>}
 </section>;
}
