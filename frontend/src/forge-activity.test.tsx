import React from 'react';
import {expect,test} from 'bun:test';
import {renderToStaticMarkup} from 'react-dom/server';
import {Activity,loadActivity,type Item,type Snapshot} from './forge-activity';

const issue:Item={workId:'w',state:'queued',number:42,title:'Repair parser'};
const pr={url:'https://github.com/team/demo/pull/17',pendingChecks:2,failedChecks:1,unresolvedThreads:3,correctionCount:4,correctionLimit:12};
function show(item:Partial<Item>,snapshot:Partial<Snapshot>={},failed=false){
 return renderToStaticMarkup(<Activity data={{items:[{...issue,...item}],...snapshot}} enabled login="alex" failed={failed}/>);
}
test('readiness comes only from the ledger, even while settling or missing approval',()=>{
 for(const state of ['monitoring','validation_pending','fixing','attention','paused']){
  const output=show({state,pr:{...pr,detail:'approval_required'}});
  expect(output).not.toMatch(/ready for review/i);
 }
 expect(show({state:'ready'})).toMatch(/ready for review/i);
 expect(show({state:'ready',pr:{...pr,detail:'approval_required'}})).toMatch(/approval/i);
 expect(show({state:'fixing',pr,sessionId:'abc'})).toMatch(/correcting/i);
 expect(show({state:'paused'})).toMatch(/paused/i);
 expect(show({state:'attention'})).toMatch(/needs you/i);
});
test('unknown reasons and unsafe URLs never become instructions or links',()=>{
 const output=show({state:'monitoring',reason:'__proto__',pr:{...pr,detail:'new_private_detail',url:'javascript:alert(1)'},sessionId:'abc'});
 expect(output).not.toMatch(/__proto__|new_private_detail|javascript:/);
 expect(output).toContain('?session=abc');
 expect(show({pr})).toContain(pr.url);
});
test('empty results distinguish incomplete scans, no assignment and foreign work',()=>{
 const scan={viewerLogin:'alex',partial:false,assignedToViewer:0,approved:1};
 expect(show({},{items:[],scan})).toContain('@alex');
 expect(show({},{items:[],scan:{...scan,partial:true}})).not.toMatch(/none are assigned/i);
 expect(show({},{items:[],scan:{...scan,actions:[{number:11,reason:'started_elsewhere'}]}})).toMatch(/another/i);
});
test('failed refresh keeps the previous issue visible and marks it stale',()=>{
 const output=show({},{},true);
 expect(output).toContain(issue.title);
 expect(output).toMatch(/stale|out of date/i);
});
test('read all pages and inspect PRs without starting work',async()=>{
 const requests:string[]=[];
 const result=await loadActivity(async suffix=>{
  requests.push(suffix);
  if(suffix.includes('workId='))return {pr};
  if(suffix.includes('cursor='))return {items:[{...issue,workId:'second',prUrl:pr.url}],fingerprint:'a'};
  return {items:[issue],nextCursor:'1',fingerprint:'a'};
 });
 expect(result.items.map(item=>item.pr?.failedChecks)).toEqual([undefined,1]);
 expect(requests).toHaveLength(3);
});
test('an inspection failure preserves earlier evidence only for the same PR',async()=>{
 const previous={items:[{...issue,prUrl:pr.url,pr}]};
 const refreshed=await loadActivity(async suffix=>{
  if(suffix)throw Error('busy');
  return {items:[{...issue,prUrl:pr.url},{...issue,workId:'other',prUrl:pr.url}]};
 },previous);
 expect(refreshed.items.map(item=>item.unavailable)).toEqual([true,true]);
 expect(refreshed.items.map(item=>item.pr)).toEqual([pr,undefined]);
});
test('pagination restarts when pending work changes',async()=>{
 let pages=0;
 const snapshot=await loadActivity(async()=>{
  pages++;
  if(pages===1)return {items:[issue],fingerprint:'a',nextCursor:'1'};
  return {items:[],fingerprint:'b'};
 });
 expect(pages).toBe(3);
 expect(snapshot.items).toHaveLength(0);
});
test('hundreds of finished PRs only cost list pages, with inspections reserved for active work',async()=>{
 const states=['merged','closed','cleaned','finished','completed'];
 const inspections:string[]=[];
 const snapshot=await loadActivity(async suffix=>{
  const query=new URLSearchParams(suffix);
  if(query.has('workId')){
   inspections.push(query.get('workId')!);
   return {pr};
  }
  const offset=Number(query.get('cursor'));
  if(offset===300)return {items:[{...issue,state:'monitoring',prUrl:pr.url}]};
  return {items:Array.from({length:100},(_,i)=>({...issue,workId:String(offset+i),state:states[i%5],prUrl:pr.url})),nextCursor:String(offset+100)};
 });
 expect(snapshot.items).toHaveLength(301);
 expect(inspections.length).toBe(1);
 expect(inspections[0]).toBe(issue.workId);
});

test('a monitoring notice takes priority over ready work until a fresh inspection clears it',async()=>{
 const items=[{...issue,workId:'review',title:'Review now',state:'ready'},
  {...issue,title:'Watch deployment',state:'monitoring',prUrl:pr.url}];
 async function read(notifiedAt?:number){
  const snapshot=await loadActivity(async suffix=>{
   if(!suffix)return {items:items.map(item=>({...item}))};
   return suffix==='&workId='+issue.workId?{pr:{...pr,detail:'deployment_required',notifiedAt}}:{};
  });
  return show({},snapshot).replace(/<[^>]+>/g,' ');
 }
 const notified=await read(1700000000000);
 expect(notified).toMatch(/Watch deployment\s+Needs you.*Review now/i);
 const cleared=await read();
 expect(cleared).toMatch(/Review now.*Watch deployment\s+Waiting on GitHub/i);
 expect(cleared).not.toMatch(/Needs you/i);
});

test('protocol v2 feedback and validation details have explanations distinct from unknown values',()=>{
 // Forge protocol-v2.md, Feedback and validation details. Keep the test independent of a sibling checkout.
 const codes=[
  'addressing_feedback','automated_review','feedback_wait','verify_evidence','evidence_changed',
  'resolving_threads','awaiting_rereview','retrying_check','mutation_pending',
  'reply_rejected','resolve_rejected','rereview_rejected','rerun_rejected',
  'reply_outcome_unknown','resolve_outcome_unknown','rereview_outcome_unknown','rerun_outcome_unknown',
  'renewed_objection','reply_changed','reply_unavailable','resolve_unavailable',
  'validation_pending','checks_pending','required_check_missing','ci_failure','external_action_required',
  'incomplete_evidence','permissions_incomplete','rule_unknown',
  'snapshot_incomplete','checks_incomplete','policy_unreadable','reviews_incomplete','snapshot_changed','mergeability_unknown',
  'draft','signature_required','deployment_required','merge_conflict','resolving_conflicts','updating_branch','base_update_limit','merge_failed',
  'capacity','resources',
  'ready','approval_required',
  'no_progress','correction_limit','copied_file',
 ];
 const render=(detail:string)=>show({state:'monitoring',pr:{...pr,detail}});
 const fallback=render('future_detail');
 expect(render('__proto__')).toBe(fallback);
 expect(codes.filter(code=>render(code)===fallback)).toEqual([]);
});

test('work reasons retain explanations and file paths without exposing finding or revision IDs',()=>{
 const render=(reason:string)=>show({state:'attention',reason});
 const digest='c'.repeat(64);
 for(const code of ['no_progress','correction_limit']){
  expect(render(code+' finding '+digest)).toBe(render(code));
 }
 const findings=['secret_detected','protected_path','unsupported_content','copied_file']
  .map((code,i)=>code+' '+digest.slice(0,i%2?40:64)+' folder/file '+i+'.txt');
 const output=render(findings.join('\n'));
 for(let i=0;i<findings.length;i++)expect(output).toContain('folder/file '+i+'.txt');
 expect(output).not.toContain(digest.slice(0,40));
 expect(render('protected_path src/page.tsx')).toContain('src/page.tsx');
});

test('only attention questions are displayed as bounded plain text',()=>{
 const question='Publish <b>now</b> or [wait](https://example.org)?';
 const output=show({state:'attention',reason:question+' '+ 'a'.repeat(2000)+'end-of-question'});
 expect(output).toContain('Publish &lt;b&gt;now&lt;/b&gt; or [wait](https://example.org)?');
 expect(output).not.toMatch(/<a |<b>now|end-of-question/);
 expect(show({state:'attention',reason:'Continue?'})).toContain('Continue?');
 expect(show({state:'attention',reason:'Check finding '+'a'.repeat(64)})).not.toContain('a'.repeat(64));
 expect(show({state:'attention',reason:'unknown_internal_code'})).toBe(show({state:'attention',reason:'other_unknown'}));
 expect(show({state:'monitoring',reason:question})).not.toContain('Publish');
 expect(show({state:'attention',pr:{...pr,detail:question}})).not.toContain('Publish');
});
