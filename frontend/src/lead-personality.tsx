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
