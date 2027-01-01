import React,{useEffect,useState} from 'react';
import {hostRequest} from './api';
import {assignmentNotice,type Scan} from './forge-state';

type Pull={url:string;detail?:string;pendingChecks:number;failedChecks:number;unresolvedThreads:number;correctionCount:number;correctionLimit:number;settlingUntil?:number;notifiedAt?:number;observedAt?:number};
type Action={number?:number|null;reason:string};
export type Item={workId:string;state:string;number?:number|null;title:string;reason?:string;sessionId?:string;prUrl?:string;pr?:Pull;unavailable?:boolean;busy?:boolean};
export type Snapshot={items:Item[];scan?:Scan&{actions?:Action[]};previous?:boolean;scanFailed?:boolean;attention?:string};
type Page=Partial<Snapshot>&{nextCursor?:string;fingerprint?:string;pr?:Pull};

const details:Record<string,string>={
 started_elsewhere:'Already started on another computer.',
 existing_branch:'This issue already has a work branch.',
 claim_pending:'Forge is reserving this issue.',
 claim_outcome_unknown:'Forge couldn’t confirm which computer reserved this issue.',
 claim_release_pending:'Forge is releasing the reservation.',
 claim_lost:'Another installation may own this issue. Check the reservation on GitHub.',
 account_changed:'Paused because the GitHub account changed.',
 assignment_changed:'Assignment changed. Forge will let the current command finish without publishing.',
 not_assigned:'Assign this issue to the signed-in GitHub account.',
 label_removed:'Approval was removed. Forge will let the current command finish without publishing.',
 label_missing:'Check the approval label on GitHub.',
 repository_changed:'Check the repository identity before continuing.',
 owner_changed:'Review the changed repository owner.',
 label_changed:'Review the changed approval label.',
 issue_changed:'Review the changed issue before continuing.',
 budget_exhausted:'Forge will continue on the next scan.',
 legacy_id:'GitHub returned an older issue identifier.',
 not_open:'The issue is no longer open.',
 missing_history:'GitHub didn’t return the approval history.',
 ambiguous_history:'Forge couldn’t verify the approval history.',
 associated_pr:'Check the existing pull request.',
 review_mention:'Check the pull request that mentions this issue.',
 existing_work:'Forge already tracks this issue.',
 existing_worktree:'A checkout already exists for this issue.',
 operation_unknown:'Check the session before retrying. The command may still be running.',
 deck_host_changed:'Check the original Deck session before continuing on this host.',
 pr_outcome_unknown:'Check GitHub to see whether the pull request was created.',
 push_rejected:'GitHub rejected the push. Check branch access and recent commits.',
 secret_detected:'Review a possible secret in the changes before publishing.',
 copied_file:'Remove the copied file from the commit before publishing.',
 protected_path:'Review changes to a protected file.',
 unsupported_content:'Review files Forge couldn’t safely publish.',
 checks_pending:'Waiting for checks to finish.',
 retrying_check:'Retrying a check.',
 required_check_missing:'Waiting for a required check to start.',
 external_action_required:'Open GitHub to authorize the blocked action.',
 addressing_feedback:'Checking review feedback against the changes.',
 resolving_threads:'Resolving addressed conversations.',
 awaiting_rereview:'Waiting for another review after corrections.',
 updating_branch:'Updating the branch with the latest target changes.',
 resolving_conflicts:'Resolving merge conflicts in the original session.',
 incomplete_evidence:'GitHub hasn’t returned enough information to confirm the result.',
 rule_unknown:'Check the merge requirements on GitHub.',
 automated_review:'Forge is evaluating feedback from an automated review.',
 feedback_wait:'Waiting for a decision on the review feedback.',
 verify_evidence:'Checking the latest changes against the reported problem.',
 evidence_changed:'The evidence changed. Forge is checking the latest version.',
 mutation_pending:'Waiting for GitHub to confirm the last update.',
 reply_rejected:'GitHub refused the reply. Check the conversation and respond on GitHub if needed.',
 resolve_rejected:'GitHub refused to resolve the conversation. Review the thread and resolve it if addressed.',
 rereview_rejected:'GitHub refused the review request. Ask the reviewer to check the changes.',
 rerun_rejected:'GitHub refused to rerun the check. Review the failed run and retry it if appropriate.',
 reply_outcome_unknown:'Forge couldn’t confirm the reply. Check the conversation on GitHub before replying again.',
 resolve_outcome_unknown:'Forge couldn’t confirm the resolution. Check the thread on GitHub before resolving it.',
 rereview_outcome_unknown:'Forge couldn’t confirm the review request. Check GitHub before requesting another review.',
 rerun_outcome_unknown:'Forge couldn’t confirm the retry. Check the run history on GitHub before retrying.',
 renewed_objection:'A reviewer raised the issue again. Read the latest conversation and respond.',
 reply_changed:'A previous reply was edited or removed. Review the conversation on GitHub.',
 reply_unavailable:'GitHub won’t allow a reply. Check the conversation and your access.',
 resolve_unavailable:'GitHub won’t allow Forge to resolve the thread. Ask someone with access to review it.',
 ci_failure:'A check failed. Open the failed run on GitHub to inspect the error.',
 permissions_incomplete:'Forge couldn’t verify access. Check the signed-in account’s repository permissions.',
 snapshot_incomplete:'GitHub returned only part of the pull request data. Check the PR for missing information.',
 checks_incomplete:'Forge couldn’t read all the checks. Review the checks on GitHub.',
 policy_unreadable:'Forge couldn’t read the merge rules. Check the target branch rules and repository access.',
 reviews_incomplete:'Forge couldn’t read all the reviews. Check the conversations on GitHub.',
 snapshot_changed:'The pull request changed during validation. Forge is checking it again.',
 mergeability_unknown:'GitHub hasn’t confirmed whether the branch can merge. Check the PR for conflicts.',
 draft:'The pull request is a draft. Mark it ready on GitHub when it can be reviewed.',
 signature_required:'The branch requires signed commits. Check which commits need a verified signature.',
 deployment_required:'A deployment must succeed before merging. Check its status and any pending approvals on GitHub.',
 merge_conflict:'Forge is resolving conflicts with the target branch in the original session.',
 correction_limit:'Forge used all 12 corrections for this pull request. The pull request and worktree are preserved. Review the changes and continue in the original session.',
 base_update_limit:'The target kept changing. Forge updated the branch three times without stable checks. Review the target and checks before continuing.',
 merge_failed:'Forge couldn’t finish the local merge. The worktree is preserved. Check Git hooks and commit signing in the original session.',
 resources:'The correction is waiting for enough CPU, memory or disk space.',
 ready:'GitHub validation has passed.',
 no_progress:'Forge stopped after two attempts at the same problem. The pull request and worktree are preserved. Review the changes and continue in the original session.',
 approval_required:'GitHub requires approval.',
 initial:'Planning the work.',
 reserve:'Reserving a session.',
 'session.create':'Creating the work session.',
 'session.send':'Sending the task to its session.',
 'operation.get':'Checking whether the command started.',
 refresh_binding:'Verifying the checkout against its project.',
 push:'Pushing the changes.',
 feedback:'Reviewing feedback.',
 'settle_git.fetch':'Checking whether the target was fetched.',
 'settle_git.push':'Checking whether the changes reached GitHub.',
 'settle_github.pr.create':'Checking whether GitHub created the pull request.',
 remote_not_refreshed:'GitHub hasn’t been checked yet.',
 waiting_user:'Open the session to continue.',
 validation_pending:'Waiting for validation.',
 settling:'Confirming that the checks remain clear.',
 waiting:'Waiting for the current step.',
 disabled:'Automatic work is paused.',
 capacity:'Waiting for a free session.',
 dependencies:'Waiting for related work to finish.',
 prepare_worktree:'Preparing a checkout.',
 recover_worktree:'Recovering the checkout.',
 fetch_target:'Fetching the target branch.',
 create_pr:'Opening a pull request.',
 observe_pr:'Checking the pull request.',
 observe_session:'Checking the session.',
 check_correction:'Verifying the correction.',
};
const states:Record<string,string>={
 reserved:'Starting',starting:'Starting',planning:'Planning',claim_pending:'Reserving issue',queued:'Queued',initial:'Planning',preparing:'Preparing work',working:'Working',running:'Working',publishing:'Publishing',
 monitoring:'Waiting on GitHub',validation_pending:'Waiting on GitHub',fix_queued:'Correction queued',fixing:'Correcting',
 ready:'Ready for review',attention:'Needs you',waiting_user:'Paused · Needs you',paused:'Paused',disabled:'Paused',
 detached:'Paused · No longer managed',deferred:'Deferred',waiting:'Waiting',closed:'Finished · Closed',merged:'Finished · Merged',
 cleaned:'Finished',finished:'Finished',completed:'Finished',
};
const finishedStates=new Set(['merged','closed','cleaned','finished','completed']);
function hasNotice(item:Item){
 return item.state==='monitoring'&&!!item.pr?.notifiedAt;
}
function priority(item:Item){
 const {state,reason}=item;
 if(hasNotice(item)||state==='attention'||state==='waiting_user'||reason==='account_changed')return 0;
 if(state==='ready')return 1;
 return state==='queued'?3:2;
}
function explain(code?:string){
 return code&&(Object.hasOwn(details,code)?details[code]:'No further details available.');
}
function explainReason(reason:string,attention:boolean){
 const text=reason.trim();
 const code=text.split(/\s/,1)[0];
 if(code==='no_progress'||code==='correction_limit')return explain(code);
 // Forge can report several files, each as "rule revision path". Paths can contain spaces.
 if(['secret_detected','protected_path','unsupported_content','copied_file'].includes(code)){
  return text.split('\n').map((line,index)=>{
   const [rule]=line.split(' ',1);
   const path=line.slice(rule.length).trim().replace(/^(?:[a-f0-9]{40}|[a-f0-9]{64})(?:\s+|$)/i,'');
   return <span key={index}>{index>0&&<br/>}{explain(rule)}{path&&<> <bdi>{path}</bdi></>}</span>;
  });
 }
 if(attention&&/\s|\?$/.test(text)){
  const question=text.replace(/\b[a-f0-9]{64}\b/gi,'[redacted]');
  return question.length>1024?question.slice(0,1024)+'…':question;
 }
 return explain(text);
}
function Row({item}:{item:Item}){
 const {state,number,title,sessionId,pr,reason}=item;
 const url=pr?.url||item.prUrl;
 const approval=state==='ready'&&!item.unavailable&&(pr?.detail||reason)==='approval_required';
 const notified=hasNotice(item);
 const label=notified?states.attention
  :reason==='account_changed'?'Paused'
  :approval?'Ready for review · Only approval is missing'
  :Object.hasOwn(states,state)?states[state]:'Status unavailable';
 const held=state==='attention'||state==='paused'||state==='detached';
 const detail=item.unavailable||held&&reason&&reason!==state?reason:pr?.detail||reason;
 return <li>
  <div className="forge-line"><strong>{number&&<>#{number} </>}{title||(!number?'Manual task':'')}</strong><b>{label}</b></div>
  {!approval&&detail&&detail!==state&&<p>{detail===reason?explainReason(detail,state==='attention'):explain(detail)}</p>}
  {notified&&<p>Forge keeps checking this pull request and will continue automatically when the issue clears.</p>}
  {item.unavailable&&<p>{item.busy?'Forge is busy. Refresh to check this PR.':'PR details unavailable.'}{pr?' Showing the previous checks.':''}</p>}
  {pr&&<>
   <p className="forge-counts">
    <span>Corrections {pr.correctionCount} of {pr.correctionLimit}</span>
    <span>Checks pending {pr.pendingChecks}</span>
    <span>Failed checks {pr.failedChecks}</span>
    <span>Unresolved conversations {pr.unresolvedThreads}</span>
   </p>
   {pr.settlingUntil&&['monitoring','validation_pending'].includes(state)&&<p>Confirming stability · Earliest review {new Date(pr.settlingUntil).toLocaleString()}</p>}
   {!!pr.observedAt&&<small>Last GitHub update {new Date(pr.observedAt).toLocaleString()}</small>}
  </>}
  <div className="forge-links">
   {url&&/^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/[1-9]\d*$/i.test(url)&&<a href={url} target="_blank" rel="noopener noreferrer">Pull request #{url.split('/').pop()}</a>}
   {sessionId&&/^[\w.-]{1,64}$/.test(sessionId)&&!sessionId.includes('..')&&<a href={'?session='+encodeURIComponent(sessionId)} target="_blank" rel="noopener noreferrer">Open session</a>}
  </div>
 </li>;
}

export function Activity({data,enabled,login,failed}:{data:Snapshot;enabled:boolean;login?:string;failed:boolean}){
 const {items,scan}=data;
 const [expanded,setExpanded]=useState(false);
 const active=items.filter(item=>!finishedStates.has(item.state)).sort((a,b)=>priority(a)-priority(b));
 const finished=items.filter(item=>finishedStates.has(item.state));
 const current=enabled&&!failed&&!data.previous&&!data.scanFailed;
 const assigned=current&&assignmentNotice(scan,login);
 const empty=current&&scan?.partial===false&&scan.approved===0&&login&&scan.viewerLogin===login;
 return <>
  {failed&&<p role="alert">These results are out of date.</p>}
  {!enabled?<p>Paused · Forge won’t start new work. Existing sessions stay available.</p>:<>
   {data.scanFailed&&<p role="alert">Forge couldn’t refresh the project. GitHub data may be stale.</p>}
   {data.previous&&<p>Previous scan · Waiting for an update after restart.</p>}
   {scan?.partial&&<p>The last scan was incomplete. Some issues may be missing.</p>}
   {assigned&&<p>{assigned}</p>}
  </>}
  {!items.length&&enabled&&!assigned&&!scan?.actions?.length&&<p>{empty?'No open issues with the approval label were found.':'No local work yet. Forge picks up open issues assigned to you with the approval label.'}</p>}
  {!!active.length&&<ul>{active.map(item=><Row key={item.workId} item={item}/>)}</ul>}
  {enabled&&!!scan?.actions?.length&&<ul>{scan.actions.map((a,i)=><li key={i}><span>{a.number&&<strong>#{a.number} </strong>}{explain(a.reason)}</span></li>)}</ul>}
  {!!finished.length&&<details onToggle={event=>setExpanded(event.currentTarget.open)}>
   <summary>Finished ({finished.length})</summary>
   {expanded&&<ul>{finished.map(item=><Row key={item.workId} item={item}/>)}</ul>}
  </details>}
 </>;
}

export async function loadActivity(read:(suffix:string)=>Promise<Page>,previous?:Snapshot,retry=true):Promise<Snapshot>{
 const first=await read('');
 if(!first.items)throw Error();
 const items=[...first.items];
 let cursor=first.nextCursor,offset=0;
 while(cursor!==undefined){
  if(!(Number(cursor)>offset&&Number(cursor)<=10000))throw Error();
  offset=Number(cursor);
  const page=await read('&cursor='+encodeURIComponent(cursor));
  if(retry&&page.fingerprint!==first.fingerprint)return loadActivity(read,previous,false);
  if(!page.items||page.fingerprint!==first.fingerprint)throw Error();
  items.push(...page.items);
  cursor=page.nextCursor;
 }
 for(const item of items){
  if(finishedStates.has(item.state))continue;
  if(!item.prUrl&&!['monitoring','validation_pending','fix_queued','fixing','ready'].includes(item.state))continue;
  try{
   item.pr=(await read('&workId='+encodeURIComponent(item.workId))).pr;
   if(!item.pr&&item.prUrl)item.unavailable=true;
  }catch(error){
   if(error instanceof Error&&error.name==='AbortError')throw error;
   item.unavailable=true;
   item.busy=error instanceof Error&&error.message==='busy';
   item.pr=previous?.items.find(old=>old.workId===item.workId&&old.prUrl===item.prUrl)?.pr;
  }
 }
 return {...first,items};
}

export function ForgeActivity({query,enabled,login}:{query:string;enabled:boolean;login?:string}){
 const [data,setData]=useState<Snapshot>(),[refresh,setRefresh]=useState(0);
 const [loading,setLoading]=useState(true),[failure,setFailure]=useState('');
 const [updated,setUpdated]=useState(0),[stale,setStale]=useState(false);
 useEffect(()=>{
  const controller=new AbortController();
  setLoading(true);
  loadActivity(async suffix=>{
   for(let attempt=0;;attempt++){
    controller.signal.throwIfAborted();
    const reply=await hostRequest('GET','/api/forge/status'+query+'&view=all'+suffix,undefined,controller.signal) as {status:string;page?:Page};
    if(reply.status==='busy'&&attempt<2){
     await new Promise(resolve=>setTimeout(resolve,100*(attempt+1)));
     continue;
    }
    if(!reply.page||reply.status!=='ok')throw Error(reply.status);
    return reply.page;
   }
  },data).then(next=>{
   if(controller.signal.aborted)return;
   setData(next);setFailure('');setUpdated(Date.now());setStale(false);
  }).catch(e=>{
   if(!controller.signal.aborted)setFailure(e.message==='busy'?'Forge is busy. Try refreshing again shortly.':e.message==='crashed'?'Forge crashed.':'Couldn’t load Forge activity.');
  }).finally(()=>{if(!controller.signal.aborted)setLoading(false);});
  return ()=>controller.abort();
 },[query,refresh,enabled]);
 useEffect(()=>{
  if(!updated)return;
  const timer=setTimeout(()=>setStale(true),300000);
  return ()=>clearTimeout(timer);
 },[updated]);
 return <section className="forge-activity" aria-label="Forge activity">
  <div className="forge-line"><h4>Activity</h4><button className="quiet" type="button" disabled={loading} onClick={()=>setRefresh(n=>n+1)}>Refresh activity</button></div>
  <small role="status">{loading?'Refreshing…':failure||`${stale?'Out of date · ':''}Read at ${new Date(updated).toLocaleTimeString()}`}</small>
  {data&&<Activity data={data} failed={!!failure} enabled={enabled} login={login}/>}
 </section>;
}
