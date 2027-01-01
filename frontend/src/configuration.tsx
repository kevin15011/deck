import {ForgeSettings} from "./forge-settings";
import {ContextModeSettings, contextModeRunners} from './context-mode-settings';
import {ToolUpdateButton,validToolUpdate,type ToolUpdate} from './tool-update';
import React,{useEffect,useRef,useState} from 'react';
import {API,hostRequest as request,type ProjectBinding,type Workspace} from './api';
import {useDisclosureMotion} from './view-motion';
import {CodebaseMemory,settingsError} from './cbm';
import {StandaloneSkills} from './standalone-skills';

export function ConfigurationView({w,connected,project,onChanged}:{w:Workspace;connected:boolean;project:ProjectBinding;onChanged:()=>Promise<void>}){
 const trusted=w.project_trust?.[project.id]??(project.root===w.project&&w.trusted);
 const [saving,setSaving]=useState(false),[error,setError]=useState('');
 const hint=React.useId();

 async function changeTrust(next:boolean){
  setSaving(true);
  setError('');
  try {
   await request('POST','/api/project/trust',{api:API,project:project.root,binding:project,trusted:next});
   try {
    await onChanged();
   } catch {
    setError('Setting saved. Reopen Project settings to refresh.');
   }
  } catch(e) {
   setError((e as Error).message);
  } finally {
   setSaving(false);
  }
 }

 return <div className="configuration-content simple-project-settings"><div className="settings-card">
  <div className="settings-row"><div>
   <label className="project-trust-control"><input type="checkbox" checked={trusted} disabled={!connected||saving} aria-describedby={hint} onChange={e=>void changeTrust(e.target.checked)}/>Trust this project</label>
   <p id={hint}>Allows Code Map to index this folder and enables reviewed editing when selected. File changes still require approval in reviewed editing modes.</p>
  </div></div>
  {saving&&<p role="status">Saving project settings…</p>}
  {error&&<p role="alert" className="error">{error}</p>}
  <CodebaseMemory key={String(trusted)} w={w} connected={connected} projectId={project.id} trusted={trusted} trustSaving={saving}/>
 </div><ForgeSettings key={w.host_id+project.id+String(trusted)+String(connected)} projectId={project.id} trusted={trusted} connected={connected}/></div>;
}
const toolIds=['codebase-memory','rtk','context7','playwright-cli','context-mode-cli'] as const;
type ToolId=typeof toolIds[number];
type RunnerState='installed'|'not_installed'|'incomplete'|'check_failed';
type RunnerId='codex'|'claude'|'agy';
const runnerNames:Record<RunnerId,string>={codex:'Codex',claude:'Claude Code',agy:'Antigravity'};
interface ToolRunner {id:RunnerId;state:RunnerState}
const validRunner=(v:unknown):v is ToolRunner=>typeof v==='object'&&v!==null&&['codex','claude','agy'].includes((v as ToolRunner).id)&&['installed','not_installed','incomplete','check_failed'].includes((v as ToolRunner).state);
interface Tool {id:ToolId;enabled:boolean;installed:boolean;version:string|null;binary_path?:string|null;managed?:boolean;update:ToolUpdate;runners?:ToolRunner[]}
function tools(v:unknown):Tool[]{
 const data=v as {api:number;tools:Tool[]};
 if(data?.api!==API||!Array.isArray(data.tools)||!toolIds.slice(0,4).every(id=>data.tools.some(tool=>tool.id===id))
  ||new Set(data.tools.map(t=>t.id)).size!==data.tools.length
  ||data.tools.some(t=>!toolIds.includes(t.id)||!validToolUpdate(t.update)
   ||typeof t.enabled!=='boolean'||typeof t.installed!=='boolean'
   ||(t.installed?typeof t.version!=='string':t.version!==null)
   ||((t.id==='playwright-cli'||t.id==='context-mode-cli')&&(t.installed||t.binary_path!=null)&&typeof t.binary_path!=='string')))throw Error('Invalid tool status');
 if(data.tools.some(t=>t.runners!==undefined&&(!Array.isArray(t.runners)||t.runners.some(r=>!validRunner(r))||new Set(t.runners.map(r=>r.id)).size!==t.runners.length)))throw Error('Invalid runner status');
 return data.tools;
}
const names:Record<ToolId,string>={'codebase-memory':'Codebase Memory',rtk:'RTK',context7:'Context7','context-mode-cli':'Context Mode CLI','playwright-cli':'Playwright CLI'};
const descriptions:Record<ToolId,string>={'codebase-memory':'Indexes trusted projects so agents can search functions and their relationships.',rtk:'Compresses command output agents read, so they use fewer tokens.',context7:'Gives agents current library documentation and code examples.','context-mode-cli':'Install the standalone context-mode command with npm. Runner plugins are managed separately.','playwright-cli':'Powers browser automation for the playwright-cli skill. Deck installs Chrome for Testing with the CLI. Open it with playwright-cli open --browser=chromium.'};
export function RtkSettings({w,connected,projectId}:{w:Workspace;connected:boolean;projectId?:string}){
 const [data,setData]=useState<Tool[]>(),[error,setError]=useState(''),[busy,setBusy]=useState<string>();
 const [changes,setChanges]=useState<{path:string;change:string}[]>([]);
 const notice=useRef<HTMLDivElement>(null);useDisclosureMotion(notice,changes.length>0);
 const alert=useRef<HTMLDivElement>(null);useDisclosureMotion(alert,!!error);
 const generation=useRef(0);
 const busyOwner=useRef<symbol | undefined>(undefined);
 function beginChange(label:string) {
  if(!connected||busyOwner.current)return;
  const owner=Symbol();
  busyOwner.current=owner;
  setBusy(label);
  return ()=>{
   if(busyOwner.current!==owner)return;
   busyOwner.current=undefined;
   setBusy(undefined);
  };
 }
 useEffect(()=>{busyOwner.current=undefined;setBusy(undefined);},[w.host_id]);
 useEffect(()=>{const turn=++generation.current;let live=true;setData(undefined);setError('');setChanges([]);
  async function refresh(){try{const result=tools(await request('GET','/api/tools'));if(live&&generation.current===turn){setData(result);setError('');}}catch(e){if(live)setError(settingsError(e));}}
  if(connected)void refresh();const focus=()=>{if(connected)void refresh();};window.addEventListener('focus',focus);
  return()=>{live=false;window.removeEventListener('focus',focus);};
 },[w.host_id,connected]);
 async function change(t:Tool,action:'install'|'update'|'enable'|'check_updates'){
  const release=beginChange(`${t.id}:${action}`);if(!release)return;
  const turn=generation.current;setError('');setChanges([]);
  try{const result=tools(await request('POST','/api/tools/'+t.id,{api:API,action,...(action==='enable'?{enabled:!t.enabled}:{})}));if(generation.current===turn)setData(result);}
  catch(e){if(generation.current===turn)setError(settingsError(e));}
  finally{release();}
 }
 async function changeRunner(t:Tool,runner:ToolRunner,action:'install'|'update'|'remove'){
  const release=beginChange(`rtk:runner:${runner.id}:${action}`);if(!release)return;
  const turn=generation.current;setError('');setChanges([]);
  try{
   const result=await request('POST',`/api/tools/rtk/runners/${runner.id}`,{api:API,action}) as {api:number;runner:ToolRunner;changes:{path:string;change:string}[]};
   if(result.api!==API||!validRunner(result.runner)||result.runner.id!==runner.id||!Array.isArray(result.changes)||result.changes.some(c=>typeof c.path!=='string'||!['created','modified','removed'].includes(c.change)))throw Error('Invalid runner result');
   if(generation.current===turn){setData(rows=>rows?.map(row=>row.id===t.id?{...row,runners:row.runners?.map(r=>r.id===runner.id?result.runner:r)}:row));setChanges(result.changes);}
  }catch(e){if(generation.current===turn)setError(settingsError(e));}
  finally{release();}
 }
 const rows:Tool[]=data??toolIds.map(id=>({id,enabled:false,installed:false,version:null,update:{state:'not_installed'} as ToolUpdate}));
 return <><div className="configuration-content simple-project-settings"><div className="settings-card">
 {rows.map(t=>{
  const standalone=t.id==='context-mode-cli';
  const external=standalone&&t.binary_path&&(!t.installed||t.managed!==true);
  const toolRow=<div className="settings-row settings-tool-row" data-setting-id={t.id}><div><div className="settings-tool-heading"><h3 id={t.id==='rtk'?'rtk-settings-heading':undefined}>{names[t.id]}</h3><span className="settings-badge" role="status">{busy?.startsWith(t.id+':')&&!busy.startsWith('rtk:runner:')?(busy.endsWith(':enable')?'Saving…':busy.endsWith(':install')?'Installing…':busy.endsWith(':check_updates')?'Checking for updates…':'Updating…'):!connected?'Waiting for connection':!data?'Checking…':t.installed?`Installed · ${t.version}`:external?'Unverified':'Not installed'}</span></div><p>{descriptions[t.id]}</p>
   {(standalone||t.id==='playwright-cli')&&t.binary_path&&<p className="settings-path">{t.binary_path}</p>}
  </div><div className="settings-row-actions">{external?<p>{t.installed?'Update with the package manager that installed this CLI.':'Check the existing executable before installing.'}</p>:t.installed?<><ToolUpdateButton update={t.update} blocked={!connected||!data||!!busy} onClick={()=>{if(!busy)void change(t,'update');}}/><button type="button" className="quiet" disabled={!connected||!data||!!busy} aria-label={`${t.update.state==='check_failed'?'Retry update check':'Check for updates'} for ${names[t.id]}`} onClick={()=>void change(t,'check_updates')}>{t.update.state==='check_failed'?'Retry':'Check for updates'}</button></>:<button type="button" className="quiet settings-primary" disabled={!connected||!data||!!busy} onClick={()=>void change(t,'install')}>Install</button>}
   {!standalone&&t.id!=='playwright-cli'&&<button type="button" className="quiet settings-switch" role="switch" aria-label={names[t.id]} aria-checked={t.enabled} disabled={!connected||!data} aria-disabled={!connected||!!busy||!data} onClick={()=>{if(!busy)void change(t,'enable');}}>{t.enabled?'On':'Off'}</button>}</div></div>;
  if(t.id!=='rtk')return <React.Fragment key={t.id}>{toolRow}</React.Fragment>;

  return <section className="rtk-settings" aria-labelledby="rtk-settings-heading" key={t.id}>
   {toolRow}
   <section className="rtk-runners" aria-label="RTK runners">
    <h4>Runners</h4><p>RTK changes the selected runner’s configuration. Restart it after a change.</p>
    {(t.runners??[{id:'codex',state:'check_failed'},{id:'claude',state:'check_failed'},{id:'agy',state:'check_failed'}] as ToolRunner[]).map(r=>{
     const name=runnerNames[r.id];
     const action=r.state==='installed'?'update':'install';
     const changing=busy?.startsWith(`rtk:runner:${r.id}:`);
     return <div className="settings-row" key={r.id} data-setting-id={`rtk-runner-${r.id}`}><div><h5>{name}</h5>
      <p role="status">{changing?(busy?.endsWith(':remove')?'Removing integration…':action==='update'?'Updating integration…':'Installing integration…'):!connected?'Waiting for connection':!data?'Checking…':r.state==='installed'?'Integration installed':r.state==='not_installed'?'Not installed':r.state==='incomplete'?'Integration incomplete':"Couldn’t check integration"}</p>
     </div><div className="settings-row-actions">
      <button type="button" className={action==='install'?'quiet settings-primary':'quiet'} aria-label={`${action==='update'?'Update':'Install'} RTK for ${name}`} disabled={!connected||!data||!t.installed||!!busy||r.state==='check_failed'} onClick={()=>void changeRunner(t,r,action)}>{action==='update'?'Update':'Install'}</button>
      <button type="button" className="quiet settings-danger" aria-label={`Remove RTK from ${name}`} disabled={!connected||!data||!t.installed||!!busy||r.state==='not_installed'||r.state==='check_failed'} onClick={()=>void changeRunner(t,r,'remove')}>Remove</button>
     </div></div>;
    })}
    <div ref={notice} hidden={!changes.length} inert={!changes.length}>
     {changes.length>0&&<div className="rtk-changes" role="status">
      <h5>RTK changed these files:</h5>
      <ul role="list">
       {changes.map(c=><li key={c.path}><span className="rtk-change-kind">{c.change}</span><span className="settings-path">{c.path}</span></li>)}
      </ul>
     </div>}
    </div>
   </section>
  </section>;
 })}
 <section className="rtk-settings" aria-labelledby="context-mode-heading">
  <div className="settings-row" data-setting-id="context-mode"><div><h3 id="context-mode-heading">Context Mode</h3><p>Keeps large tool output out of the conversation.</p></div></div>
  <section className="rtk-runners" aria-label="Context Mode runners"><h4>Runners</h4>
   {contextModeRunners.map(runner=><ContextModeSettings key={w.host_id+':'+projectId+':'+runner} runner={runner} projectId={projectId} connected={connected} blocked={!!busy} beginChange={beginChange}/>)}
  </section>
 </section>
 </div><div ref={alert} hidden={!error} inert={!error}>{error&&<p className="error" role="alert">{error}</p>}</div></div>
 <StandaloneSkills key={w.host_id} hostId={w.host_id} connected={connected}/></>;
}
