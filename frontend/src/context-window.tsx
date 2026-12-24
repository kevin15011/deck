import React from 'react';
import type {Session,Receipt} from './api';
import type {AutoCompact,AutoCompactRunner} from './auto-compact';
import {SecondaryInfo} from './secondary-info';
export interface ContextReading {basis:'codex-last-total'|'claude-context-usage'|'agy-acp-usage';tokens:number|null;capacity:number|null;compact_window?:number|null;native_thread_id:string;native_turn_id:string;attempt:string;model_id:string|null;observed_ms:number}
const count=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
export function contextReading(value:unknown,attempt?:string,thread?:string|null,turn?:string|null):ContextReading|undefined {
 if(!value||typeof value!=='object'||!('observation' in value)||('compacted' in value&&value.compacted))return;
 const c=value.observation as ContextReading|undefined;
 if(!c||(c.basis!=='codex-last-total'&&c.basis!=='claude-context-usage'&&c.basis!=='agy-acp-usage')||!attempt||c.attempt!==attempt||!thread||c.native_thread_id!==thread||!turn||c.native_turn_id!==turn||!count(c.observed_ms)||c.observed_ms>8.64e15||!(c.tokens===null||count(c.tokens))||!(c.capacity===null||count(c.capacity)&&c.capacity>0)||!(c.compact_window==null||count(c.compact_window)&&c.compact_window>0)||!(c.model_id===null||typeof c.model_id==='string'&&c.model_id.length<=256))return;
 return c;
}
const counters=['input_tokens','cached_read_tokens','cached_write_tokens','output_tokens','thought_tokens','total_tokens'] as const;
export type TurnUsage=Partial<Record<typeof counters[number],number|null>>&{
 basis:'codex-last'|'agy-turn'|'claude-result';
 native_thread_id:string;native_turn_id:string;attempt:string;model_id?:string|null;observed_ms:number;
};
const validId=(s:unknown)=>typeof s==='string'&&s.length>0&&s.length<=256&&!/[\u0000-\u001f\u007f-\u009f]/.test(s);
export function turnUsageReading(value:unknown,attempt?:string,thread?:string|null,turn?:string|null):TurnUsage|undefined {
 if(!value||typeof value!=='object'||!('turn_usage' in value)||('compacted' in value&&value.compacted))return;
 const u=value.turn_usage as TurnUsage|undefined;
 if(!u||!['codex-last','agy-turn','claude-result'].includes(u.basis)
  ||![attempt,thread,turn].every(validId)||u.attempt!==attempt||u.native_thread_id!==thread||u.native_turn_id!==turn
  ||(u.model_id!=null&&!validId(u.model_id))||!count(u.observed_ms)||u.observed_ms>8.64e15
  ||!counters.every(k=>u[k]==null||count(u[k]))||!counters.some(k=>count(u[k])))return;
 return u;
}
function uncachedInput(u:TurnUsage){
 const {input_tokens:input,cached_read_tokens:read,cached_write_tokens:write}=u;
 if(input==null)return;
 if(u.basis!=='codex-last')return input;
 const cachedWrite=write??0;
 return read!=null&&count(read+cachedWrite)&&read+cachedWrite<=input?input-read-cachedWrite:undefined;
}
export function cachePercent(u?:TurnUsage){
 if(!u||u.cached_read_tokens==null)return;
 const input=uncachedInput(u);
 // Claude and ACP count newly written input separately. Codex input includes all prompt tokens.
 const writes=u.basis==='codex-last'?u.cached_write_tokens??0:u.cached_write_tokens;
 if(input==null||writes==null)return;
 const total=input+u.cached_read_tokens+writes;
 if(count(total)&&total>0)return Math.round(u.cached_read_tokens/total*100);
}
function UsageDetails({usage:u}:{usage:TurnUsage}){
 const percent=cachePercent(u);
 const input=uncachedInput(u);
 const rows=[['Cache read',u.cached_read_tokens],['Cache write',u.cached_write_tokens],
  [input==null?'Total input':'Uncached input',input??u.input_tokens],['Output',u.output_tokens],['Thought',u.thought_tokens],['Total',u.total_tokens]] as const;
 return <div className="secondary-info-section context-window-counts">
  <h3>{u.cached_read_tokens!=null||u.cached_write_tokens!=null?'Prompt cache':'Last usage'}</h3>
  {percent!=null&&<p className="secondary-info-primary">{percent}% cached</p>}
  <dl className="secondary-info-facts">
   {rows.map(([label,value])=>value!=null&&<div key={label}><dt>{label}</dt><dd>{number(value)}</dd></div>)}
  </dl>
  <p className="secondary-info-note">These are {u.basis==='codex-last'?'the last request’s':'the last turn’s'} usage counters. The window above shows current context occupancy.</p>
 </div>;
}

// Current Lead selection; receipt history remains intact.
export function leadContextReceipt(session:Session|undefined,receipts:readonly Receipt[]):Receipt|undefined {
 const native=session?.native;
 if(!native)return;
 return receipts.filter(r=>r.session===session.id&&r.phase!=='queued'
  &&r.thread===native.thread&&r.mode===native.mode
  &&(!session.contract||(r.configuration?.session_contract?.generation===session.contract.generation
   &&r.configuration.session_contract.leadTask===session.contract.leadTask))).at(-1);
}
const runnerForBasis:Record<ContextReading['basis'],AutoCompactRunner>={
 'agy-acp-usage':'agy',
 'codex-last-total':'codex',
 'claude-context-usage':'claude',
};
export function contextCompactLimit(c?:ContextReading,settings?:AutoCompact){
 if(!c||!settings)return;
 const runner=runnerForBasis[c.basis];
 return settings[runner]?(settings.windows?.[runner]??settings.window):undefined;
}

export function contextEstimate(c?:ContextReading,fallbackCompactWindow?:number){
 const used=c?.tokens??null,modelMax=c?.capacity??null;
 const compactWindow=c?.compact_window??fallbackCompactWindow??null;
 const autoCompact=compactWindow!==null&&(modelMax===null||compactWindow<modelMax)?compactWindow:null;
 const max=autoCompact??modelMax;
 // Claude reports the window occupancy itself, so the percentage is the plain ratio. Codex reserves a baseline.
 const percent=used===null||max===null?null:c?.basis!=='codex-last-total'?Math.min(100,Math.round(used/max*100)):max<=12000?100:100-Math.round(Math.min(100,Math.max(0,max-12000-Math.max(used-12000,0))/(max-12000)*100));
 return {used,max,percent,modelMax,autoCompact};
}
const number=(v:number)=>v.toLocaleString('en-US');
const compact=(v:number)=>new Intl.NumberFormat('en-US',{notation:'compact',maximumSignificantDigits:3}).format(v).toLowerCase();
export function ContextWindowIndicator({observation:c,turnUsage,compactLimit,owner='Agent',resetKey=''}:{observation?:ContextReading;turnUsage?:TurnUsage;compactLimit?:number;owner?:string;resetKey?:string}){
 const {used,max,percent}=contextEstimate(c,compactLimit);
 const summary=percent!==null&&used!==null&&max!==null?`≈${percent}% · ${compact(used)} / ${compact(max)}`:used!==null?`${compact(used)} used`:max!==null?`${compact(max)} max`:'Context unavailable';
 const rate=cachePercent(turnUsage);
 const cache=rate==null?'':` · ${rate}% cache`;
 const label=rate==null?summary:<>{summary}<span className={rate<10?'context-cache context-cache--warning':'context-cache'}>{cache}</span></>;
 return <SecondaryInfo title={`${owner} context`} label={label} accessibleLabel={`${owner} context details: ${summary}${cache}`} className="context-window" resetKey={resetKey}>
  <p className="secondary-info-kicker">Context window</p>
  <ContextWindowDetails observation={c} turnUsage={turnUsage} compactLimit={compactLimit} resetKey={resetKey}/>
 </SecondaryInfo>;
}

export function ContextWindowDetails({observation:c,turnUsage,compactLimit,resetKey=''}:{observation?:ContextReading;turnUsage?:TurnUsage;compactLimit?:number;resetKey?:string}) {
 const {used,max,percent,modelMax,autoCompact}=contextEstimate(c,compactLimit);
 return <>
  <p className="secondary-info-primary">{percent!==null?<>≈{percent}%<span> used</span></>:used!==null?<>{number(used)}<span> tokens used</span></>:max!==null?<>{number(max)}<span> token maximum</span></>:'Not reported yet'}</p>{percent!==null&&used!==null&&max!==null&&<p className="secondary-info-caption context-window-counts">{number(used)} <span>/ {number(max)} tokens</span></p>}
  {c?<><p className="secondary-info-note">{c.basis==='claude-context-usage'?'Claude estimate: tokens in the current request, from the last response and local counts, against the active window.':c.basis==='agy-acp-usage'?'Antigravity reports tokens used and the model window size.':'Codex estimate: the percentage reserves a 12,000-token baseline.'}</p>
   <dl className="secondary-info-facts">
    {c.model_id&&<div><dt>Model</dt><dd>{c.model_id}</dd></div>}
    {autoCompact!==null&&modelMax!==null&&<>
     <div><dt>Auto-compact</dt><dd>{number(autoCompact)} tokens</dd></div>
     <div><dt>Model window</dt><dd>{number(modelMax)} tokens</dd></div>
    </>}
   </dl>
   <p className="secondary-info-note">Last observed <time dateTime={new Date(c.observed_ms).toISOString()}>{new Date(c.observed_ms).toLocaleTimeString()}</time> · Attempt {resetKey.split(':').at(-1)||'1'}</p></>:<p className="secondary-info-note">Updates when the runner reports context usage.</p>}
  {turnUsage&&<UsageDetails usage={turnUsage}/>}
 </>;
}
