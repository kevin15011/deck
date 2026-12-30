import {retryState} from './provider-retry';
import React,{useLayoutEffect,useRef} from 'react';
import {gsap} from 'gsap';
import {active,type Receipt} from './api';
import {executionIssueLabel} from './execution-issue';

function selectProcessingReceipt(rows:Receipt[]){
 const queuedMessage=rows.find(row=>row.phase==='queued'&&!row.continuation);
 const receipt=rows.find(active)
  ?? rows.find(row=>row.executionIssue?.recovery==='settling'||(!row.executionIssue&&row.phase==='uncertain'&&row.settling))
  ?? rows.find(row=>row.executionIssue?.recovery==='wait')
  ?? queuedMessage
  ?? rows.find(row=>row.phase==='queued');
 return {receipt,queuedMessage};
}

function schedulerWait(detail:string){
 return detail.startsWith('Waiting for a Lead slot ')||detail.startsWith('Waiting for subagent ');
}

export function queuedWaitDetail(detail: string) {
 if(schedulerWait(detail))return true;
 return /^Waiting for (codex|claude|agy) (update|qualification)(:|$)/.test(detail);
}

export function processingState(rows:Receipt[],connected:boolean,sending:boolean,unconfirmed=false){
 if(!connected)return {phase:'connection',label:'Reconnecting to Lead…'};
 const {receipt,queuedMessage}=selectProcessingReceipt(rows);
 if(sending)return {phase:'sending',label:'Sending…'};
 if(!receipt)return unconfirmed?{phase:'waiting',label:'Checking delivery…'}:{phase:'idle',label:''};
 if(receipt.executionIssue?.recovery==='settling')return {phase:'waiting',label:'Waiting for Lead execution to stop'};
 if(receipt.phase==='uncertain'&&(!receipt.executionIssue||receipt.executionIssue.recovery==='wait'))return {phase:'waiting',label:'Waiting for previous Lead turn to settle'};
 const decisions=receipt.decisions.filter(d=>!d.task||d.task==='lead').filter(d=>['pending','responded','dispatching','uncertain'].includes(d.state));
 if(decisions.some(d=>d.questions.length))return {phase:'question',label:'Waiting for your answer'};
 if(decisions.length)return {phase:'approval',label:'Waiting for your approval'};
 if(receipt.executionIssue?.recovery==='wait')return {phase:'waiting',label:executionIssueLabel(receipt.executionIssue)};
 const retry=receipt.phase==='running'&&!receipt.cancel_requested?retryState(receipt.context):undefined;
 if(retry)return {phase:'waiting',label:`Waiting for ${retry.runner} to retry…`};
 if(receipt.context&&typeof receipt.context==='object'&&'compacting' in receipt.context&&receipt.context.compacting)return {phase:'compacting',label:'Compacting context…'};
 if(receipt.phase==='queued'){
  if(receipt.claude_startup_retry)return {phase:'waiting',label:'Claude startup retry queued'};
  if(queuedWaitDetail(receipt.detail))return {phase:'waiting',label:receipt.detail};
  return {phase:'waiting',label:receipt.continuation?'Subagent result queued for Lead':'Message queued'};
 }
 if(receipt.phase==='cancelling')return {phase:'waiting',label:'Stopping Lead…'};
 if(receipt.continuation){
  if(queuedMessage)return {phase:'waiting',label:'Message queued while Lead reviews a subagent result'};
  if(receipt.phase==='running')return {phase:'working',label:'Reviewing a subagent result…'};
 }
 if(['accepted','preparing','dispatching'].includes(receipt.phase)){
  const claude=receipt.configuration?.session_contract?.members.lead?.runnerId==='claude';
  return {phase:'preparing',label:claude&&receipt.detail.endsWith('…')?receipt.detail:'Starting Lead…'};
 }
 return {phase:'working',label:'Working…'};
}
export function ProcessingProgress({rows,connected,sending,unconfirmed,children}:{rows:Receipt[];connected:boolean;sending:boolean;unconfirmed?:boolean;children:React.ReactNode}){
 const {phase,label}=processingState(rows,connected,sending,unconfirmed),ref=useRef<HTMLSpanElement>(null);
 useLayoutEffect(()=>{const node=ref.current;if(!node||phase==='idle')return;const media=gsap.matchMedia();media.add('(prefers-reduced-motion: no-preference)',()=>{gsap.to(node,{opacity:.35,duration:.8,repeat:-1,yoyo:true,ease:'sine.inOut'});});return()=>{media.revert();};},[phase]);
 return <div className="lead-progress" data-phase={phase}><span className="lead-progress-status" role="status" aria-live="polite" aria-atomic="true"><span ref={ref} className="lead-progress-dot" aria-hidden="true"/><span className="lead-progress-label" data-scheduler-wait={schedulerWait(label)||undefined}>{label}</span></span>{children}</div>;
}
