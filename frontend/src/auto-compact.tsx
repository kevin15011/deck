import {useEffect,useId,useRef,useState} from 'react';
import {API,hostRequest} from './api';

export type AutoCompactRunner='claude'|'codex'|'agy';
type TokenWindow=250000|500000;
const validWindow=(n:unknown):n is TokenWindow=>n===250000||n===500000;
export interface AutoCompact {window:number;windows?:Record<AutoCompactRunner,TokenWindow>;claude:boolean;codex:boolean;agy:boolean}

export function parseAutoCompact(v:unknown):AutoCompact{
 const d=v as Record<string,unknown>|null;
 if(typeof d!=='object'||d===null||d.api!==API||!validWindow(d.window)||typeof d.claude!=='boolean'||typeof d.codex!=='boolean'||typeof d.agy!=='boolean')throw Error('Invalid automatic compaction settings');
 const base={window:d.window,claude:d.claude,codex:d.codex,agy:d.agy};
 if(d.windows===undefined)return base;
 const w=d.windows as Record<string,unknown>|null;
 if(!w||!validWindow(w.claude)||!validWindow(w.codex)||!validWindow(w.agy))throw Error('Invalid automatic compaction windows');
 return {...base,windows:{claude:w.claude,codex:w.codex,agy:w.agy}};
}

const tokens=(n:number)=>n%1000===0?`${n/1000}K`:n.toLocaleString();

/** Host-wide automatic compaction intent, shared by every runner row. */
export function useAutoCompact(connected:boolean,host:string){
 const [data,setData]=useState<AutoCompact>(),[busy,setBusy]=useState<AutoCompactRunner>(),[error,setError]=useState<{runner?:AutoCompactRunner;message:string}>();
 const generation=useRef(0);
 useEffect(()=>{
  const turn=++generation.current;setData(undefined);setError(undefined);setBusy(undefined);
  if(!connected)return;
  const controller=new AbortController();
  void hostRequest('GET','/api/runners/auto-compact',undefined,controller.signal)
   .then(v=>{if(generation.current===turn)setData(parseAutoCompact(v));})
   .catch(e=>{if(!controller.signal.aborted&&generation.current===turn)setError({message:(e as Error).message});});
  return()=>controller.abort();
 },[connected,host]);
 async function change(runner:AutoCompactRunner,enabled:boolean,window?:TokenWindow){
  if(busy)return;
  const turn=generation.current;setBusy(runner);setError(undefined);
  try{const next=parseAutoCompact(await hostRequest('POST',`/api/runners/auto-compact/${runner}`,{api:API,enabled,window}));if(generation.current===turn)setData(next);}
  catch(e){if(generation.current===turn)setError({runner,message:(e as Error).message});}
  finally{if(generation.current===turn)setBusy(undefined);}
 }
 return {data,busy,error,change};
}

export function AutoCompactToggle({runner,name,state,connected}:{runner:AutoCompactRunner;name:string;state:ReturnType<typeof useAutoCompact>;connected:boolean}){
 const hint=useId();
 const {data,busy,error,change}=state;
 const limit=data?.windows?.[runner]??data?.window??500000;
 const disabled=!connected||!data||!!busy;
 return <div className="runner-auto-compact" data-setting-id={`auto-compact-${runner}`}>
  <label className="project-trust-control"><input type="checkbox" checked={data?.[runner]??true} disabled={disabled} aria-describedby={hint} onChange={e=>void change(runner,e.target.checked)}/>Auto-compact</label>
  <label>Token limit <select aria-label={name+' auto-compact token limit'} disabled={disabled||!data?.[runner]||!data.windows}
   value={limit} onChange={e=>{const n=Number(e.target.value);if(validWindow(n))void change(runner,data?.[runner]??true,n);}}>
   <option value={250000}>250K</option><option value={500000}>500K</option>
  </select></label>
  <p id={hint}>{name} summarizes the conversation when its context reaches {tokens(limit)} tokens, so later turns send fewer tokens. Applies to new {name} processes. When off, {name} uses its own default.</p>
  {busy===runner&&<p role="status">Saving…</p>}
  {error&&(!error.runner||error.runner===runner)&&<p role="alert" className="error">{error.message}</p>}
 </div>;
}
