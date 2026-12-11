import React,{useEffect,useRef,useState} from 'react';
import {API,request,type Workspace} from './api';
import {ReceiptDetails} from './motion';
import {useDisclosureMotion} from './view-motion';
import {Markdown} from './markdown';
type Check={item:string;command:string;cwd:string;exit_code:number;duration_ms:number;thread:string;turn:string};
type Review={id:string;owner:string;phase:string;candidate:{id:string;inputs:Record<string,string>};native_session:string|null;native_turn:string|null;model:string|null;commands:Check[];report:string;treatment:string|null;delivery:string;prompt:string};
type Change={completions?:{root:string;candidate:string;review:string;completed_ms:number}[];request:{id:string;session:string;intent:string;acceptance:string;scope:string[];check:string;command_source:string};revision:number;owner:string;roots:string[];completion:string;reviews:Review[];findings:{id:string;severity:string;text:string;resolved_by:string|null}[];artifacts:{operation:string;name:string;phase:string;body:string}[];gaps?:string[]};
const obj=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
function hasValidChangeRequest(change:Record<string,unknown>):boolean{
 return obj(change.request)
  && ['id','session','intent','acceptance','check','command_source'].every(
   key=>typeof change.request![key as never]==='string',
  )
  && Array.isArray(change.request.scope)
  && change.request.scope.every(path=>typeof path==='string');
}

function hasValidCommandEvidence(command:unknown):boolean{
 return obj(command)
  && ['item','command','cwd','thread','turn'].every(key=>typeof command[key]==='string')
  && Number.isSafeInteger(command.exit_code)
  && Number.isSafeInteger(command.duration_ms);
}

function hasValidReviewEvidence(review:unknown):boolean{
 return obj(review)
  && ['id','owner','phase','report','delivery','prompt'].every(key=>typeof review[key]==='string')
  && ['native_session','native_turn','model','treatment'].every(
   key=>review[key]===null||typeof review[key]==='string',
  )
  && obj(review.candidate)
  && typeof review.candidate.id==='string'
  && obj(review.candidate.inputs)
  && Object.values(review.candidate.inputs).every(input=>typeof input==='string')
  && Array.isArray(review.commands)
  && !review.commands.some(command=>!hasValidCommandEvidence(command));
}

export function changes(v:unknown):Change[]{
 if(!obj(v)||v.api!==API||!Array.isArray(v.changes))throw new Error('Incompatible change projection');

 for(const c of v.changes){
  if(
   !obj(c)||!hasValidChangeRequest(c)
   || !Number.isSafeInteger(c.revision)||typeof c.owner!=='string'||typeof c.completion!=='string'
   || !Array.isArray(c.roots)||!c.roots.every(root=>typeof root==='string')
   || (c.gaps!==undefined&&(!Array.isArray(c.gaps)||!c.gaps.every(gap=>typeof gap==='string')))
   || !Array.isArray(c.reviews)||!Array.isArray(c.findings)||!Array.isArray(c.artifacts)
   || (c.completions!==undefined&&!Array.isArray(c.completions))
  )throw new Error('Invalid change ownership or evidence');

  for(const review of c.reviews){
   if(!hasValidReviewEvidence(review))throw new Error('Invalid review or native check evidence');
  }
  for(const f of c.findings)if(!obj(f)||!['id','severity','text'].every(k=>typeof f[k]==='string')||!(f.resolved_by===null||typeof f.resolved_by==='string'))throw new Error('Invalid finding');
  for(const a of c.artifacts)if(!obj(a)||!['operation','name','phase','body'].every(k=>typeof a[k]==='string'))throw new Error('Invalid artifact');
 }
 return v.changes as Change[];
}
export function ChangeView({w,session,connected,onError}:{w?:Workspace;session:string;connected:boolean;onError:(s:string)=>void}){
 const [list,setList]=useState<Change[]>([]),[open,setOpen]=useState(false),[busy,setBusy]=useState(false);const body=useRef<HTMLDivElement>(null);useDisclosureMotion(body,open);
 const key=w?`deck2.change.${w.host_id}.${session}`:'';
 const [form,setForm]=useState({id:'',intent:'',acceptance:'',scope:'',check:'',command_source:'',artifact_permission:false});
 useEffect(()=>{if(!key)return;try{const saved=localStorage.getItem(key);setForm(saved?JSON.parse(saved):{id:'',intent:'',acceptance:'',scope:'',check:'',command_source:'',artifact_permission:false});}catch(e){onError(String(e));}},[key]);
 function field(k:string,value:string|boolean){setForm(old=>{const next={...old,[k]:value};try{if(key)localStorage.setItem(key,JSON.stringify(next));}catch(e){onError(String(e));}return next;});}
 useEffect(()=>{if(!connected)return;let stopped=false;const controller=new AbortController();let timer:ReturnType<typeof setTimeout>;async function poll(){try{const next=changes(await request('GET','/api/changes',undefined,controller.signal));if(!stopped)setList(next);}catch(e){if(!stopped)onError(String(e));}if(!stopped)timer=setTimeout(poll,750);}void poll();return()=>{stopped=true;controller.abort();clearTimeout(timer);};},[connected]);
 const c=list.find(c=>c.request.session===session);
 async function create(){if(!w||busy)return;setBusy(true);try{const result=await request('POST','/api/changes',{api:API,...form,session,scope:form.scope.split('\n').map(s=>s.trim()).filter(Boolean)});const next=changes({api:API,changes:[result]});setList(old=>[...old.filter(c=>c.request.session!==session),...next]);}catch(e){onError(String(e));}finally{setBusy(false);}}
 return <section className="change-section task" aria-label="Developer change"><h3>Developer change</h3>{c?<><p className="activity-summary">{c.request.intent}</p><p role="status">{c.completion==='completed'?'Change completed':c.completion==='pending'?'Completion pending native cleanup':'Change incomplete'} · {c.owner} · revision {c.revision}</p><Markdown text={c.request.acceptance}/><p className="activity-meta">Permitted edits: {c.request.scope.join(', ')}. Check: /usr/bin/python3 -I -B {c.request.check} · source {c.request.command_source}</p><p className="activity-meta">{c.roots.length} implementation attempts retained. {c.completions?.length||0} historical completion receipts retained. A completed model turn does not complete this change. Snapshots bind input identity; the native read-only profile does not confine all reads to the project.</p>{c.gaps?.map((gap,i)=><p className="activity-meta" key={i}>{gap}</p>)}{c.reviews.map(r=><article className="task" key={r.id}><h4>Independent Quality · {r.phase}</h4><p className="activity-meta">{r.model} · {r.id} · candidate {r.candidate.id}</p>{r.commands.map(e=><div key={e.item}><code>{e.command}</code><p>Exit {e.exit_code} · {e.duration_ms} ms</p><p className="activity-meta">{e.cwd}</p></div>)}<Markdown text={r.report}/><p>{r.treatment?'Lead treatment: '+r.treatment:'Lead treatment required'}</p><ReceiptDetails><p>Fresh native session: {r.native_session} · turn {r.native_turn}</p><pre>{r.delivery}</pre><pre>{r.prompt}</pre><pre>{JSON.stringify(r.candidate.inputs,null,2)}</pre></ReceiptDetails></article>)}{c.findings.map(f=><article className="task" key={f.id}><strong>{f.severity} · {f.resolved_by?'Resolved by current review':'Open finding'}</strong><p>{f.text}</p><p className="activity-meta">{f.id}{f.resolved_by?' · '+f.resolved_by:''}</p></article>)}{c.artifacts.map(a=><article key={a.operation} className="task"><strong>{a.name} · {a.phase}</strong><Markdown text={a.body}/></article>)}</>:<><p className="activity-meta">Record intent and permitted paths, then select Developer change and a fresh execution. This route supports a bounded ordinary text project and a dependency-free Python check.</p><button className="quiet" aria-expanded={open} onClick={()=>setOpen(v=>!v)}>Record scoped intent</button><div ref={body} hidden={!open} inert={!open} aria-hidden={!open}><form onSubmit={e=>{e.preventDefault();void create();}}>{[['id','Change ID'],['intent','Intent'],['acceptance','Acceptance examples'],['scope','Permitted existing paths (one per line)'],['check','Python check path'],['command_source','Project command source path']].map(([k,label])=><label key={k}>{label}<textarea aria-label={label} required maxLength={4096} value={String(form[k as keyof typeof form])} onChange={e=>field(k!,e.target.value)}/></label>)}<label><input type="checkbox" required checked={form.artifact_permission} onChange={e=>field('artifact_permission',e.target.checked)}/>Allow Lead to create the finite lifecycle artifacts under this change ID. Existing artifacts are preserved.</label><p className="activity-meta">Check command must appear in its project source. Snapshot includes all ordinary project inputs (32 files maximum); .git and managed OpenSpec artifacts excluded. No installed dependencies, network or build writes are qualified.</p><button className="quiet" disabled={!connected||busy||!w?.trusted}>Save scoped intent</button></form></div></>}</section>;
}
