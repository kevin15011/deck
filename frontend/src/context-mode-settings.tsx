import React,{useEffect,useRef,useState} from 'react';
import {API,HttpError,hostRequest as request} from './api';
import {settingsError} from './cbm';
import {CodexRestartPrompt} from './codex-server-restart';

export const contextModeRunners=['codex','claude','opencode','agy'] as const;
type Runner=typeof contextModeRunners[number];
const runnerNames:Record<Runner,string>={codex:'Codex',claude:'Claude Code',opencode:'OpenCode',agy:'Antigravity'};
const path='/api/tools/context-mode';
const labels={install:'Install',update:'Update',migrate:'Install',refresh:'Refresh',repair:'Repair',enable:'Enable',disable:'Disable',uninstall:'Uninstall'} as const;
type Action=keyof typeof labels;
const stateLabels={
 not_installed:'Not installed',installed:'Package detected',incomplete:'Setup incomplete',stale:'Integration needs an update',
 standalone:'Standalone MCP configured',migration_available:'Standalone MCP configured',conflict:'Conflicting configuration',
 disabled:'Disabled',check_failed:'Couldn’t check status',
} as const;
type Status={
 state:keyof typeof stateLabels;
 version:string|null;
 detail:string;
 outcome:'installed'|'updated'|'current'|null;
 source?:string;
 plugin?:string;
 mcp?:string;
 hooks?:string;
 effective?:string;
 loaded_version?:string|null;
 available_version?:string|null;
 verified?:boolean;
 desired?:'native'|'enabled'|'disabled';
 pending?:boolean;
 diagnostic?:string|null;
 actions?:Action[];
};

function parseStatus(value:unknown):Status {
 const status=value as Status & {api:number};
 const optionalString=(value:unknown)=>value===undefined||value===null||typeof value==='string';
 if(status?.api!==API||!Object.hasOwn(stateLabels,status.state)
  ||(status.version!==null&&typeof status.version!=='string')||typeof status.detail!=='string'
  ||(status.outcome!==null&&!['installed','updated','current'].includes(status.outcome))
  ||![status.source,status.plugin,status.mcp,status.hooks,status.effective,status.loaded_version,status.available_version,status.diagnostic].every(optionalString)
  ||(status.verified!==undefined&&typeof status.verified!=='boolean')
  ||(status.pending!==undefined&&typeof status.pending!=='boolean')
  ||(status.desired!==undefined&&!['native','enabled','disabled'].includes(status.desired))
  ||(status.actions!==undefined&&(!Array.isArray(status.actions)||status.actions.some(action=>typeof action!=='string')))) {
  throw Error('Invalid Context Mode status');
 }
 return {...status,actions:status.actions&&[...new Set(status.actions.filter(action=>Object.hasOwn(labels,action)))]};
}

function availableActions(status:Status|undefined,runner:Runner):Action[] {
 if(status?.actions)return status.actions;
 // Older hosts did not advertise actions or support OpenCode.
 if(runner==='opencode')return ['refresh'];
 switch(status?.state){
  case 'not_installed':case 'incomplete':return ['install','refresh'];
  case 'installed':case 'stale':return ['update','refresh'];
  case 'migration_available':return ['migrate','refresh'];
  default:return ['refresh'];
 }
}

const evidence=(value:string|null|undefined)=>value?.replaceAll('_',' ').replace(/^./,letter=>letter.toUpperCase())||'Unknown';

export function ContextModeSettings({runner,projectId,connected,blocked,beginChange}:{
 runner:Runner;projectId?:string;connected:boolean;blocked:boolean;
 beginChange:(label:string)=>(()=>void)|undefined;
}) {
 const [status,setStatus]=useState<Status>();
 const [action,setAction]=useState<Action>();
 const [restart,setRestart]=useState<'recommended'|'later'|'complete'>();
 const [error,setError]=useState('');
 const [notice,setNotice]=useState('');
 const [checking,setChecking]=useState(false);
 const lifetime=useRef(0);
 const query=projectId?`?projectId=${encodeURIComponent(projectId)}`:'';
 const runnerPath=`${path}/runners/${runner}${query}`;
 const inspectPath=runner==='codex'?path+query:runnerPath;
 const name=runnerNames[runner];
 const heading=React.useId();
 const actions=availableActions(status,runner);
 const codexRepair=runner==='codex'&&status?.state==='stale'&&actions.includes('repair');
 const disabled=!connected||blocked||checking||!!action;

 async function inspect(signal?:AbortSignal) {
  return parseStatus(await request('GET',inspectPath,undefined,signal));
 }

 useEffect(()=>{
  const turn=++lifetime.current;
  const controller=new AbortController();
  setStatus(undefined);
  setError('');
  setNotice('');
  setAction(undefined);
  setRestart(undefined);
  setChecking(connected);
  if(connected)void inspect(controller.signal).then(result=>{
   if(turn===lifetime.current)setStatus(result);
  }).catch(e=>{
   if(turn===lifetime.current)setError(settingsError(e));
  }).finally(()=>{
   if(turn===lifetime.current)setChecking(false);
  });
  return ()=>{
   lifetime.current++;
   controller.abort();
  };
 },[connected,inspectPath]);

 async function change(next:Action) {
  if(disabled||!actions.includes(next))return;
  const confirm=next==='uninstall'?`Uninstall the Deck-managed Context Mode integration for ${name}?`:
   next==='repair'&&codexRepair?'Repair the obsolete Context Mode server entry and remove matching obsolete hooks in Codex? Deck will keep the repaired path current. Codex retains control of the plugin and hook approvals.':
   next==='migrate'?`Install the official Context Mode plugin for ${name} and replace the existing standalone MCP registration?`:undefined;
  if(confirm&&!window.confirm(confirm))return;
  const release=beginChange('context-mode:'+next);
  if(!release)return;
  const turn=lifetime.current;
  setAction(next);
  setError('');
  setNotice('');
  setRestart(undefined);
  try {
   const result=parseStatus(await request('POST',runnerPath,{api:API,action:next}));
   if(turn!==lifetime.current)return;
   setStatus(result);
   if(!result.actions&&(result.outcome==='installed'||result.outcome==='updated'))setRestart('recommended');
  } catch(e) {
   if(turn!==lifetime.current)return;
   // Legacy request enums reject Refresh during deserialization, before any action can run.
   const legacyRefresh=next==='refresh'&&status?.actions===undefined&&e instanceof HttpError&&e.status===422;
   if(!legacyRefresh)setError(settingsError(e));
   setStatus(undefined);
   try {
    const result=await inspect();
    if(turn===lifetime.current){
     setStatus(result);
     if(legacyRefresh)setNotice('This host supports a passive status check only.');
    }
   } catch(inspectionError) {
    if(turn===lifetime.current&&legacyRefresh)setError(settingsError(inspectionError));
   }
  } finally {
   if(turn===lifetime.current)setAction(undefined);
   release();
  }
 }

 const verified=status?.verified===true&&!status.pending&&status.desired!=='disabled'
  &&(status.state==='installed'||status.state==='standalone');
 return <section className="settings-row" data-setting-id={`context-mode-runner-${runner}`} aria-labelledby={heading} aria-busy={checking||!!action}>
  <div>
   <h5 id={heading}>{name}</h5>
   <p role="status">{!connected?'Waiting for connection':action?`${action==='migrate'?'Migrate':labels[action]} in progress…`:
    checking?'Checking…':codexRepair?'Registration needs repair':status?verified?'Integration verified':stateLabels[status.state]:`Couldn’t check ${name}`}</p>
   {connected&&status&&<>
    <p>Installed version <strong>{status.version||'Unknown'}</strong> · Active version <strong>{status.loaded_version||'Unknown'}</strong> · Available version <strong>{status.available_version||'Unknown'}</strong></p>
    <p>Source <strong>{evidence(status.source)}</strong> · Deck preference <strong>{status.desired==='native'?'Follow runner':evidence(status.desired)}</strong></p>
    <p>Plugin <strong>{evidence(status.plugin)}</strong> · MCP <strong>{evidence(status.mcp)}</strong> · Hooks <strong>{evidence(status.hooks)}</strong></p>
    <p>Effective registration <strong>{evidence(status.effective)}</strong> · Verification <strong>{verified?'Verified':'Unverified'}</strong></p>
    {status.pending&&<p role="status">Pending reconciliation or adoption by the runner.</p>}
    {status.detail&&<p>{status.detail}</p>}
    {status.diagnostic&&status.diagnostic!==status.detail&&<p>{status.diagnostic}</p>}
    {status.available_version&&status.version&&status.available_version!==status.version&&status.actions?.includes('update')&&
     <p role="status">The catalog lists a different version. Review it before updating.</p>}
   </>}
   {restart==='recommended'&&runner==='claude'&&<p role="status">Restart Claude Code to load the plugin changes.</p>}
   {restart==='recommended'&&runner==='agy'&&<p role="status">Start a new Antigravity turn to load the MCP changes.</p>}
   {restart==='recommended'&&runner==='codex'&&<CodexRestartPrompt connected={connected} projectId={projectId}
    onLater={()=>setRestart('later')} onRestart={()=>setRestart('complete')}/>}
   {restart==='later'&&<p role="status">Restart Codex when you’re ready from Settings → Agents &amp; tools → Codex.</p>}
   {restart==='complete'&&<p role="status">Codex server restarted.</p>}
   {notice&&<p role="status">{notice}</p>}
   {error&&<p className="error" role="alert">{error}</p>}
  </div>
  <div className="settings-row-actions">
   {actions.map(next=>{
    const label=next==='install'&&status?.state==='incomplete'?'Finish setup':labels[next];
    const verb=label==='Finish setup'?'Finish Context Mode setup':`${label} Context Mode${next==='refresh'?' status':''}`;
    return <button key={next} type="button" className={next==='uninstall'?'quiet settings-danger':next==='install'||next==='migrate'?'quiet settings-primary':'quiet'}
     disabled={disabled} aria-label={`${verb} for ${name}`} onClick={()=>void change(next)}>{label}</button>;
   })}
  </div>
 </section>;
}
