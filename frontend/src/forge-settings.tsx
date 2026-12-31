import React,{useEffect,useId,useState} from 'react';
import {hostRequest,load,type MemberAssignment} from './api';
import {profilesKey,readProfiles,matchingProfile} from './assignment-profiles';
import {lastAssignmentsKey,memberIds,restoreAssignments} from './last-assignments';
import {AssignmentFields} from './workspace-dialogs';
import {peopleList,saveAndRead,type Reply} from './forge-state';

type Settings={
 leadLimit:number;attention?:string|null;revision:number;enabled:boolean;disabled?:boolean;unmatched?:boolean;repository:string;target:string;label:string;
 ownerType?:string;people:string[];members?:Record<string,MemberAssignment>;approvals:'relay'|'yolo';instructions:string;
};
type Snapshot=Settings|{uncertain:true;host:string;changed?:boolean}|{reauthorized:true};
type Choices={ownerType:string;target:string;labels:{name:string;id:string}[]};
type Runners=React.ComponentProps<typeof AssignmentFields>['runners'];
const messages:Record<string,string>={
 unavailable:'Forge isn’t available in this Deck installation.',
 restricted:'Forge needs a trusted project outside a Forge worktree.',
 not_git:'Open a Git repository to use Forge.',
 incompatible:'Use a compatible Forge development build.',
 gh_missing:'Install GitHub CLI (gh) and sign in with gh auth login.',
 sign_in:'Sign in to GitHub with gh auth login.',
 github_unavailable:'Couldn’t reach GitHub. Check your connection and try again.',
 repository:'Repository not found. Check owner/name and your GitHub access.',
 label:'Choose a label that exists in this repository.',
 person:'Check the GitHub usernames. Use each person only once.',
 organization:'Add at least one person who can approve issues for this organization.',
 model:'Choose an available runner, model and reasoning level.',
 storage:'Deck couldn’t access Forge settings. Check the storage directory.',
 stale:'The settings or GitHub identities changed. Review the latest values before saving again.',
 unauthorized:'Forge couldn’t verify this storage identity or GitHub sign-in. Check gh auth status. Settings bound to a previous Deck identity require Forge recovery.',
 busy:'Forge is busy. Refresh to check the latest settings.',
 invalid:'Check the branch, label and instructions, then try again.',
};
const message=(status:string)=>messages[status]??'The result is unknown. Check the latest settings before trying again.';

export function ForgeSettings({projectId,trusted,connected}:{projectId:string;trusted:boolean;connected:boolean}){
 const query='?projectId='+encodeURIComponent(projectId);
 const path='/api/forge/settings'+query;
 const [snapshot,setSnapshot]=useState<Snapshot>(),[error,setError]=useState(''),[busy,setBusy]=useState(false);
 const [version,setVersion]=useState(0),[review,setReview]=useState(0);
 async function load(body?:unknown){
  setBusy(true);setError('');
  const call=(value?:unknown)=>hostRequest(value?'POST':'GET',path,value) as Promise<Reply<Snapshot>>;
  const result=await saveAndRead(call,body);
  if(result.error==='stale'||result.error==='unknown')setReview(n=>n+1);
  const data=result.data;
  setSnapshot(data&&'disabled' in data&&data.disabled&&snapshot&&'revision' in snapshot
   ?{...snapshot,enabled:false,unmatched:false,revision:data.revision}:data);
  setError(result.error);
  setBusy(false);
 }
 useEffect(()=>{if(trusted&&connected)void load();},[trusted,connected,version]);
 const refresh=()=>setVersion(n=>n+1);
 return <section className="settings-card forge-settings" aria-label="Forge">
  <h3>Forge · Experimental</h3>
  {!trusted?<p>Trust this project to use Forge.</p>:!connected?<p>Reconnect to check Forge settings.</p>:<>
   {error&&<p role={error==='unavailable'?'status':'alert'}>{message(error)}</p>}
   {busy&&<p role="status">Checking Forge settings…</p>}
   {!busy&&!snapshot&&error!=='unavailable'&&<button type="button" className="quiet" onClick={refresh}>Refresh Forge settings</button>}
   {snapshot&&('uncertain' in snapshot?<div>
    {snapshot.changed?<p>Forge is bound to a previous Deck host. Reauthorize this project to review its settings and turn it on again.</p>:<p>Deck’s database may have been restored or replaced. Forge can’t start new sessions. Reauthorizing changes this host’s identity and turns Forge off for all projects. Existing sessions and history stay in place.</p>}
    <button type="button" disabled={busy} onClick={()=>void load({action:'reauthorize',host:snapshot.host})}>Reauthorize Forge</button>
   </div>:'reauthorized' in snapshot?<div><p>Storage reauthorized. Turn Forge on again for each project you want to use.</p><button type="button" onClick={refresh}>Review settings</button></div>:
   <ForgeForm key={snapshot.revision+':'+version+':'+review} saved={snapshot} query={query} busy={busy} save={load}/>)}
  </>}
 </section>;
}

function completeTeam(team:Record<string,MemberAssignment>){
 return Object.fromEntries(memberIds.map(role=>[role,team[role]??team.lead]));
}

function ForgeForm({saved,query,busy,save}:{saved:Settings;query:string;busy:boolean;save:(body:unknown)=>Promise<void>}){
 const hint=useId();
 const [repository,setRepository]=useState(saved.repository??''),[target,setTarget]=useState(saved.target??''),[label,setLabel]=useState(saved.label??'');
 const [people,setPeople]=useState(saved.people?.join(', ')??''),[instructions,setInstructions]=useState(saved.instructions??'');
 const [profiles]=useState(()=>readProfiles(load(profilesKey)).filter(p=>p.members.lead).map(p=>({...p,members:completeTeam(p.members)})));
 const [members,setMembers]=useState(saved.members),[approvals,setApprovals]=useState(saved.approvals??'relay');
 const [modelError,setModelError]=useState(false);
 const [runners,setRunners]=useState<Runners>([]),[choices,setChoices]=useState<Choices>(),[lookupError,setLookupError]=useState('');
 const [retry,setRetry]=useState(0);
 useEffect(()=>{
  const controller=new AbortController();
  void hostRequest('GET','/api/models'+query,undefined,controller.signal).then(value=>{
   const data=value as {runners:Runners};
   if(controller.signal.aborted)return;
   if(!Array.isArray(data.runners)||data.runners.some(r=>!r||typeof r.runnerId!=='string'||typeof r.label!=='string'||!Array.isArray(r.models)||r.models.some(m=>!m||typeof m.modelId!=='string'||!Array.isArray(m.thinkingLevels))))throw Error();
   const runner=data.runners.find(r=>r.available&&r.models.length);
   setRunners(data.runners);setModelError(!runner);
   if(runner){
    const last=restoreAssignments(load(lastAssignmentsKey),data.runners);
    last.lead??={runnerId:runner.runnerId,modelId:runner.models[0].modelId};
    setMembers(team=>team??completeTeam(last));
   }
  }).catch(()=>{if(!controller.signal.aborted)setModelError(true);});
  return ()=>controller.abort();
 },[query,retry]);
 useEffect(()=>{
  setLookupError('');setChoices(undefined);
  if(!/^[\w.-]+\/[\w.-]+$/.test(repository))return;
  const controller=new AbortController();
  const timer=setTimeout(async()=>{
   try{
    const result=await hostRequest('POST','/api/forge/settings'+query,{action:'lookup',repository},controller.signal) as Reply<Choices>;
    if(controller.signal.aborted)return;
    if(!result.data){setLookupError(result.status);return;}
    const data=result.data;
    if(!Array.isArray(data.labels)||data.labels.some(l=>!l||typeof l.name!=='string'||typeof l.id!=='string')){
     setLookupError('github_unavailable');return;
    }
    setChoices(data);
    setTarget(old=>old||data.target||'');
    setLabel(old=>old||data.labels.find(l=>l.name.toLowerCase()==='approved')?.name||'');
   }catch{if(!controller.signal.aborted)setLookupError('github_unavailable');}
  },350);
  return ()=>{clearTimeout(timer);controller.abort();};
 },[query,repository,retry]);
 const org=(choices?.ownerType??saved.ownerType)==='Organization';
 const on=saved.enabled||saved.unmatched;
 const tooLong=new TextEncoder().encode(instructions).length>4096;
 const enable=()=>void save({action:'enable',expectedRevision:saved.revision,repository,target,label,people:peopleList(people),members,approvals,instructions});
 const [custom,setCustom]=useState(false);
 const profile=members&&!custom?matchingProfile(profiles,members):undefined;
 const unavailable=memberIds.filter(role=>{
  const a=members?.[role];
  const model=runners.find(r=>r.available&&r.runnerId===a?.runnerId)?.models.find(m=>m.modelId===a?.modelId);
  return !model||!!a?.thinking&&!model.thinkingLevels.includes(a.thinking);
 });
 const ready=!tooLong&&!!(!unavailable.length&&choices?.labels.some(l=>l.name===label)&&target.trim()&&(!org||peopleList(people).length));
 return <>
  <div className="settings-row">
   <div><strong>Work on approved issues</strong>
    <p id={hint}>Turning this on lets Forge create and update its own branches, open pull requests and send up to three correction turns per pull request with your chosen profile. Forge never merges pull requests automatically.</p>
   </div>
   <button type="button" className="quiet settings-switch" role="switch" aria-label="Work on approved issues" aria-describedby={hint} aria-checked={!!on} disabled={busy||(!on&&!ready)} onClick={()=>on?void save({action:'disable',expectedRevision:saved.revision}):enable()}>{on?'On':'Off'}</button>
  </div>
  {saved.leadLimit===1?<p role="status">One place is kept for you. In Settings → Agents &amp; tools, set “Main sessions at once” to at least 2 so Forge can start work.</p>
   :saved.enabled&&saved.attention&&<p role="status">{saved.attention}</p>}
  {!on&&!ready&&<p role="status">Choose a repository, label, target branch, required approvers and work profile to turn Forge on.</p>}
  {saved.unmatched&&<p role="alert">Forge reports this project is on, but Deck has paused new work. Turn it off and review the settings before enabling again.</p>}
  <fieldset disabled={busy}>
   <label>GitHub repository<input value={repository} placeholder="owner/repository" onChange={e=>{setRepository(e.target.value.trim());setChoices(undefined);setTarget('');setLabel('');}}/></label>
   {lookupError&&<div><p role="alert">{message(lookupError)}</p><button type="button" className="quiet" onClick={()=>setRetry(n=>n+1)}>Retry GitHub lookup</button></div>}
   <div className="forge-pair">
    <label>Approval label<select value={label} disabled={!choices} onChange={e=>setLabel(e.target.value)}>
     <option value="">Choose a label</option>
     {label&&!choices?.labels.some(l=>l.name===label)&&<option disabled value={label}>{label}</option>}
     {choices?.labels.map(l=><option key={l.id}>{l.name}</option>)}
    </select></label>
    <label>Target branch<input value={target} onChange={e=>setTarget(e.target.value)}/></label>
   </div>
   {choices&&(!choices.labels.length||label&&!choices.labels.some(l=>l.name===label))&&<p role="alert">Choose an existing label or create one in GitHub. <button type="button" className="quiet" onClick={()=>setRetry(n=>n+1)}>Refresh labels</button></p>}
   <label>Who can approve {org?'(required)':'(optional)'}<input value={people} placeholder="GitHub usernames, separated by commas" onChange={e=>setPeople(e.target.value)}/></label>
   <p>{org?'Add at least one person who can approve issues for this organization.':'The repository owner can always approve. Leave this empty unless someone else should also be able to approve.'}</p>
   <label>Work profile<select value={profile?.name??''} disabled={!members} onChange={e=>{
    const selected=profiles.find(p=>p.name===e.target.value);
    if(selected)setMembers(selected.members);
    setCustom(!selected);
   }}>
    <option value="">Custom team</option>
    {profiles.map(p=><option key={p.name}>{p.name}</option>)}
   </select></label>
   <p>Forge keeps a copy. Editing or deleting a Deck profile won’t change Forge until you save here again.</p>
   <p>Lead runs the coordinator and each issue’s main session. The other roles are its subagents.</p>
   {modelError&&<div><p role="alert">No models available. Check your runner sign-in.</p><button type="button" className="quiet" onClick={()=>setRetry(n=>n+1)}>Refresh models</button></div>}
   {members&&memberIds.map(role=>{
    const a=members[role];
    return <details key={role}>
     <summary>{role} · {a.runnerId} · {a.modelId} · {a.thinking||'Default reasoning'}</summary>
     <AssignmentFields runners={runners} value={a} onChange={value=>setMembers({...members,[role]:value})}/>
    </details>;
   })}
   {members&&runners.length>0&&unavailable.map(role=><p key={role} role="alert">Choose an available model and reasoning level for {role}.</p>)}
   <label>Approvals<select value={approvals} onChange={e=>setApprovals(e.target.value as Settings['approvals'])}><option value="relay">Ask first</option><option value="yolo">YOLO · Allow broader permissions</option></select></label>
   {approvals==='relay'&&<p>Work pauses and the request appears in the session. Activity in the session header shows how many approvals are pending.</p>}
   <label>Coordinator instructions (optional)<textarea rows={2} maxLength={4096} value={instructions} onChange={e=>setInstructions(e.target.value)}/></label>
   {tooLong&&<p role="alert">Shorten the instructions to 4,096 UTF-8 bytes.</p>}
   {saved.enabled&&<button className="settings-primary" type="button" disabled={!ready} onClick={enable}>Save changes</button>}
  </fieldset>
 </>;
}
