import React from 'react';
import type {ExecutionIssue} from './api';
import {redactText} from './redaction';

const cause:Record<ExecutionIssue['kind'],string>={
 transport:'Runner communication failed',
 identity:'Runner event identity could not be verified',
 configuration:'Runner configuration blocked execution',
 cancelled:'Cancellation recorded',
 interrupted:'Execution interrupted',
 uncertain:'Execution outcome unknown',
 failure:'Execution failed',
 waiting:'Execution waiting',
};
const cancellation:Record<ExecutionIssue['source'],string>={
 user:'Cancellation requested by the user',
 lead:'Cancellation inherited from the Lead turn',
 task:'Task cancellation recorded',
 authority:'Execution cancelled after authorization changed',
 shutdown:'Execution cancelled during shutdown',
 runtime:'Execution cancelled by the runtime',
 unknown:cause.cancelled,
};
const guidance:Record<ExecutionIssue['recovery'],string>={
 settling:'Deck is waiting to confirm that execution has stopped. You can keep drafting.',
 continue:'You can continue in this session. Review any partial output before sending a new message.',
 review:'Review the history, partial output, and decisions before taking further action.',
 wait:'Wait for the pending work or respond to any approval or question shown.',
};

export function executionIssueLabel(issue:ExecutionIssue){
 return issue.kind==='cancelled'?cancellation[issue.source]:cause[issue.kind];
}

export function ExecutionNotice({record,className}:{
 record:{phase:string;detail:string;executionIssue?:ExecutionIssue;settling?:boolean};
 className?:string;
}){
 const {executionIssue:issue,phase,detail,settling}=record;
 if(issue){
  const diagnostics=[
   detail&&redactText(detail,512),
   issue.category&&redactText(issue.category,120),
   issue.method&&redactText(issue.method,120),
   issue.queuedFrames===undefined?undefined:`${issue.queuedFrames} queued frames`,
   issue.queuedBytes===undefined?undefined:`${issue.queuedBytes} queued bytes`,
   issue.oldestMs===undefined?undefined:`Oldest frame ${issue.oldestMs} ms`,
  ].filter(Boolean);
  return <p role="status" className={className}>
   <strong>{executionIssueLabel(issue)}.</strong>{' '}{guidance[issue.recovery]}
   {diagnostics.length>0&&<small><br/>{diagnostics.join(' · ')}</small>}
  </p>;
 }
 if(!['failed','uncertain','cancelled','cancelling','dispatching'].includes(phase))return null;
 const next=phase==='uncertain'?guidance[settling?'settling':'review']:undefined;
 if(!detail&&!next)return null;
 return <p role="status" className={className}>{redactText(detail,4096)}{detail&&next?' ':null}{next}</p>;
}
