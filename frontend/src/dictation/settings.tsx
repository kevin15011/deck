import React,{useEffect,useRef,useState} from 'react';
import {livePreviewEnabled,saveLivePreview} from './live-preview';
import {copyText} from '../clipboard';
import {CleanupFailure,dictation,dictationMessage,guidance,type DictationState,type DictationSummary,type LegacyPreview,type SetupOptions} from './contract';

const labels:Record<DictationState,string>={
 disabled:'Disabled',missing:'Handy not found',invalid:'Unsafe location',incompatible:'Incompatible version',
 dependencies:'Missing dependencies',display:'Graphical session unavailable',discovered:'Detected',
 'no-models':'No downloaded models','model-missing':'Selected model unavailable',
 unverified:'Unverified',verified:'Verified',changed:'Installation changed',error:'Check failed',
};

const pendingLabels:Record<string,string>={
 install:'Installing Handy with Homebrew… You can close Settings. Keep this page open and refresh Handy when you return.',open:'Opening Handy…',test:'Testing with synthetic audio…',
 cleanup:'Checking legacy files…',remove:'Removing legacy files…',
};

const installCommands={
 Homebrew:'brew install --cask handy',
 AppImage:'chmod 700 ~/Applications/Handy.AppImage',
 Debian:'sudo apt install ./Handy_*.deb',
};

function InstallCommand({name}:{name:keyof typeof installCommands}){
 const [notice,setNotice]=useState('');
 const command=installCommands[name];
 async function copy(){
  try{await copyText(command);setNotice('Copied.');}
  catch{setNotice('Select the command and copy it manually.');}
 }
 return <div className="settings-actions">
  <code className="settings-path" style={{userSelect:'all'}}>{command}</code>
  <button type="button" aria-label={`Copy ${name} command`} onClick={copy}>Copy</button>
  <span role="status">{notice}</span>
 </div>;
}

function hostAdvice(s:DictationSummary){
 if(s.state!=='error'||!s.code)return guidance[s.state];
 if(!s.available){
  if(s.code==='dictation-timeout')return 'Listing Handy models timed out. Check that Handy opens on the host, then refresh.';
  if(s.code==='dictation-engine-output-limit')return 'The model catalog exceeded Deck’s size limit. Update Handy and Deck, then refresh.';
  if(s.code==='dictation-engine-failed')return 'Deck could not list models. Open Handy on the host, check its setup and refresh.';
 }
 return dictationMessage(s.code);
}

function HostDetails({summary:s}:{summary:DictationSummary}){
 const mac=s.platform==='macos',wsl=s.platform==='wsl';
 const run=s.lastRun;
 return <div>
  <p>{mac?'macOS':wsl?'WSL':'Linux'} · {s.arch} · {s.version||'Version unknown'}{s.source&&' · '+s.source}
   {s.checkedAt&&' · Checked '+new Date(s.checkedAt).toLocaleString()}</p>
  {s.path?<code className="settings-path">{s.path}</code>:<p>Executable path unavailable.</p>}
  {run&&<p>Last successful run · {run.modelId} · {run.backend||'Backend unknown'} · {(run.audioMs/1000).toFixed(1)} s audio · {(run.elapsedMs/1000).toFixed(1)} s processing</p>}
  <details open={['missing','invalid','dependencies','display','incompatible'].includes(s.state)}>
   <summary>Host setup</summary>
   {s.state==='incompatible'&&<p>Deck could not use this Handy version or read its model catalog. Check the executable path above. If Deck still finds an older copy after updating, correct or remove the service override and restart Deck.</p>}
   {!mac&&<details open={s.state==='display'||s.state==='dependencies'}>
    <summary>Linux dependencies and {wsl?'WSLg':'desktop access'}</summary>
    <p>Handy needs GTK 3 and WebKitGTK 4.1 runtime libraries. AppImages also need FUSE 2 support or an extracted copy. Without FUSE, point Deck to the extracted AppRun launcher.</p>
    <p>{wsl?'Open a Linux GUI app in the same WSL 2 distribution to check WSLg. If it fails, check WSLg is enabled and up to date.':'Open Handy in your signed-in desktop session.'}</p>
    <p>Restart Deck as the same user with access to the session socket and its actual X11 (DISPLAY) or Wayland (WAYLAND_DISPLAY and XDG_RUNTIME_DIR) variables. Without graphics, only dictation is unavailable.</p>
   </details>}
   <p>Download the {mac?'DMG':'AppImage'} for your host from <a href="https://github.com/cjpais/Handy/releases" target="_blank" rel="noreferrer">Handy releases</a>.
    {mac?' Open the DMG and drag Handy.app into ~/Applications for your user.':
     ` Save it as ~/Applications/Handy.AppImage${wsl?' inside the Deck WSL distribution':''}, then make it executable.`}</p>
   {mac?<details><summary>Install with Homebrew instead</summary><InstallCommand name="Homebrew"/></details>:<>
    <InstallCommand name="AppImage"/>
    <details><summary>Debian or Ubuntu package instead</summary>
     <p>This installs system-wide with administrator privileges. Use only in a directory containing just the intended official Handy .deb package.</p>
     <InstallCommand name="Debian"/>
    </details>
   </>}
   <p>For {mac?'a custom location':'an AppImage or extracted launcher'}, set <code>DECK_HANDY_CLI</code> to the full absolute executable path in the Deck service environment, then restart the service.</p>
   <p>Open Handy on the host, download a model and configure language and acceleration. Enable Handy here, then refresh and run Test.</p>
  </details>
 </div>;
}

function Models({summary:s,pending,select}:{summary:DictationSummary;pending:boolean;select:(id:string|null)=>void}){
 const ultra=s.models.find(m=>/parakeet.*ultra/i.test(m.label+' '+m.id)&&m.languages.some(code=>/^es(-|$)/i.test(code)));
 return <div className="settings-row">
  <label htmlFor="handy-model">Dictation model</label>
  <select className="settings-select" id="handy-model" value={s.selected??''} disabled={pending||!s.enabled||s.active}
   onChange={e=>select(e.currentTarget.value||null)}>
   <option value="">Follow Handy</option>
   {s.selected&&!s.models.some(m=>m.id===s.selected)&&<option value={s.selected} disabled>{s.selected} · Unavailable</option>}
   {s.models.map(m=><option key={m.id} value={m.id} disabled={!m.downloaded||m.downloading}>
    {m.label}{m.downloading?' · Downloading':!m.downloaded?' · Not downloaded':''}
   </option>)}
  </select>
  <div>
   <p>Follow Handy uses its selected model on each run. Handy controls the current language and translation.</p>
   {s.legacyLanguage&&<p>Previous Deck language · {s.legacyLanguage} (for reference only)</p>}
   {ultra&&<p>For Spanish, try {ultra.label}.</p>}
   {!!s.models.length&&<details><summary>Model languages</summary>
    {s.models.map(m=><p key={m.id}><strong>{m.label}</strong> · {m.languages.join(', ')||'Languages unknown'}</p>)}
   </details>}
  </div>
 </div>;
}

function ConfirmDialog({preview,cancel,confirm}:{preview?:LegacyPreview;cancel:()=>void;confirm:()=>void}){
 const dialog=useRef<HTMLDialogElement>(null);
 useEffect(()=>{dialog.current?.showModal();},[]);
 function dismiss(){
  dialog.current?.close();
  cancel();
 }
 return <dialog ref={dialog} className="workspace-dialog" aria-labelledby="handy-confirm-title" aria-describedby="handy-confirm-description"
  onCancel={event=>{event.preventDefault();event.stopPropagation();dismiss();}}>
  <h2 id="handy-confirm-title">{preview?'Delete legacy dictation files?':'Install Handy?'}</h2>
  <div id="handy-confirm-description">
  {preview?<>
   <p>These files belong to Deck on the host. Deletion is permanent. Handy and its models stay installed.</p>
   <ul>{preview.items.map(item=><li key={item.name}>{item.name} · {item.bytes.toLocaleString()} bytes</li>)}</ul>
   <p>Total · {preview.bytes.toLocaleString()} bytes</p>
  </>:<p>Homebrew will download Handy from the internet and install it in ~/Applications on the Deck host. This won’t enable dictation or download models.</p>}
  </div>
  <div className="dialog-actions">
   <button type="button" onClick={dismiss}>Cancel</button>
   <button type="button" className={preview?'settings-danger':'settings-primary'} onClick={confirm}>{preview?'Delete files':'Install Handy'}</button>
  </div>
 </dialog>;
}

export function DictationSettings(){
 const [setup,setSetup]=useState<SetupOptions>();
 const [confirmInstall,setConfirmInstall]=useState(false);
 const installButton=useRef<HTMLButtonElement>(null);
 const awaitingReturn=useRef(false);
 const [returned,setReturned]=useState(false);
 const [live,setLive]=useState(livePreviewEnabled);
 const restoreCleanup=useRef(false);
 const [summary,setSummary]=useState<DictationSummary>();
 const [pending,setPending]=useState('');
 const [error,setError]=useState('');
 const [cleanupFailed,setCleanupFailed]=useState(false);
 const [preview,setPreview]=useState<LegacyPreview>();
 const previewButton=useRef<HTMLButtonElement>(null);
 const [cleanupNote,setCleanupNote]=useState('');
 const current=useRef<AbortController|null>(null);
 async function discover(signal:AbortSignal){
  const options=await dictation.setup(signal).catch(()=>undefined);
  if(!signal.aborted)setSetup(options);
 }
 async function run(label:string,action:(signal:AbortSignal)=>Promise<void>){
  if(current.current)return;
  const controller=new AbortController();
  current.current=controller;
  setPending(label);
  setCleanupFailed(false);
  setError('');
  try{await action(controller.signal);}
  catch(e){
   if(controller.signal.aborted)return;
   setCleanupFailed(e instanceof CleanupFailure&&e.message!=='dictation-unsafe-path');
   setError(dictationMessage(e));
   // Never leave a previous verification on screen after a failed check.
   if(label!=='cleanup'&&label!=='remove'){
    setSetup(undefined);
    setSummary(undefined);
    if(label!=='load'){
     try{
      const result=await dictation.summary(controller.signal);
      if(!controller.signal.aborted){setSummary(result);await discover(controller.signal);}
     }catch{/* Keep the original error and retry action. */}
    }
   }
  }finally{
   if(current.current===controller){current.current=null;setPending('');}
  }
 }
 function check(label:string,action:(signal:AbortSignal)=>Promise<DictationSummary>){
  return run(label,async signal=>{
   const result=await action(signal);
   if(signal.aborted)return;
   setSummary(result);
   if(label==='load'||label==='refresh'||label==='save')await discover(signal);
  });
 }
 function performSetup(action:'install'|'open'){
  setConfirmInstall(false);
  void run(action,async signal=>{
   awaitingReturn.current=action==='open'&&!!summary?.enabled;
   try{await dictation.confirm(signal,action);}
   catch(e){
    if(signal.aborted)return;
    awaitingReturn.current=false;
    setReturned(false);
    const code=e instanceof Error?e.message:'';
    setError(code==='dictation-timeout'||code==='dictation-response'||e instanceof TypeError
     ?'Could not confirm the setup result. Check Handy on the host before trying again.'
     :code==='dictation-busy'?'Handy is busy. Refresh when the host operation finishes.':dictationMessage(e));
   }
   if(signal.aborted)return;
   const result=await dictation.summary(signal);
   if(signal.aborted)return;
   setSummary(result);
   await discover(signal);
  });
 }
 useEffect(()=>{
  function onReturn(){
   if(!awaitingReturn.current||document.hidden)return;
   awaitingReturn.current=false;
   setReturned(true);
  }
  window.addEventListener('focus',onReturn);
  document.addEventListener('visibilitychange',onReturn);
  return()=>{
   window.removeEventListener('focus',onReturn);
   document.removeEventListener('visibilitychange',onReturn);
  };
 },[]);
 // A fast return can arrive before the launch response or while another check is pending.
 useEffect(()=>{
  if(!returned||pending||preview||confirmInstall)return;
  setReturned(false);
  if(summary?.enabled&&!summary.active)void check('refresh',dictation.refresh);
 },[returned,pending,summary,preview,confirmInstall]);
 useEffect(()=>{
  void check('load',dictation.summary);
  return()=>{current.current?.abort();current.current=null;};
 },[]);
 useEffect(()=>{
  if(restoreCleanup.current&&!pending&&!preview){
   restoreCleanup.current=false;
   if(document.activeElement===document.body)previewButton.current?.focus({preventScroll:true});
  }
 },[pending,preview]);
 function cleanup(token?:string){
  restoreCleanup.current=true;
  setPreview(undefined);
  setCleanupNote('');
  void run(token===undefined?'cleanup':'remove',async signal=>{
   const result=token===undefined?await dictation.preview(signal):await dictation.cleanup(signal,token);
   if(signal.aborted)return;
   if(token===undefined&&result.items.length)setPreview(result);
   else setCleanupNote(result.items.length?'Files remain. Preview again to review them.':'No eligible legacy files remain.');
  });
 }
 const busy=!!pending;
 const advice=summary&&hostAdvice(summary);
 const warning=dictationMessage('dictation-unsafe-path');
 return <section className="settings-card handy-settings" data-setting-id="handy" aria-labelledby="handy-title">
  <div className="settings-row settings-tool-row">
   <div><h3 id="handy-title">Handy</h3>
    <p>Record in this browser. Stop to transcribe the full recording on the Deck host. Text stays in your draft until you send it.</p>
   </div>
   {summary&&<button type="button" role="switch" className="quiet settings-switch" aria-label="Handy" aria-checked={summary.enabled}
    disabled={busy||summary.active} onClick={()=>void check('save',signal=>dictation.save(signal,{enabled:!summary.enabled,selected:summary.selected}))}>{summary.enabled?'On':'Off'}</button>}
  </div>
  <div className="settings-row">
   <div role="status" data-state={summary?.state}>
    {summary&&<><strong>{labels[summary.state]}</strong><p>{advice}</p></>}
    {summary?.active&&<p>Host busy. Refresh when processing finishes.</p>}
    {pending&&<p>{pendingLabels[pending]??'Checking host…'}</p>}
   </div>
   <div className="settings-actions">
    {summary&&setup?.canInstall&&<button ref={installButton} type="button" className="settings-primary"
     disabled={busy||summary.active} aria-haspopup="dialog" onClick={()=>setConfirmInstall(true)}>Install Handy</button>}
    {summary&&setup?.canOpen&&<button type="button" className="settings-primary" aria-describedby="handy-download"
     disabled={busy||summary.active} onClick={()=>performSetup('open')}>Open Handy</button>}
    <button type="button" disabled={busy} onClick={()=>void check('refresh',dictation.refresh)}>Refresh</button>
    <button type="button" disabled={busy||!summary?.enabled||!summary.available||summary.active}
     aria-describedby="handy-test" onClick={()=>void check('test',dictation.test)}>Test</button>
   </div>
   {summary&&<p id="handy-download">To get Parakeet Ultra, open Handy on the host and download it in Settings → Models. Deck can’t download models for you. {summary.enabled?'Return here when it finishes or use Refresh.':'Enable dictation here when it finishes, then refresh.'}</p>}
   <p id="handy-test">Test uses synthetic audio without opening your microphone.</p>
   {error&&error!==advice&&<p role="alert">{error}</p>}
   {(cleanupFailed||summary?.cleanupWarning==='dictation-unsafe-path')&&error!==warning&&advice!==warning&&<p role="alert">{warning}</p>}
   {summary&&<HostDetails summary={summary}/>}
  </div>
  <div className="settings-row settings-tool-row">
   <div><label htmlFor="handy-live"><strong>Live preview</strong></label>
    <p id="handy-live-help">Send recent audio to the Deck host while recording for a provisional preview. Repeated model loads use extra resources. Applies to the next recording in this browser.</p>
   </div>
   <input type="checkbox" id="handy-live" aria-describedby="handy-live-help" checked={live}
    onChange={event=>{saveLivePreview(event.target.checked);setLive(event.target.checked);}}/>
  </div>
  {summary&&<Models summary={summary} pending={busy} select={selected=>void check('save',signal=>dictation.save(signal,{enabled:summary.enabled,selected}))}/>}
  <div className="settings-row settings-tool-row">
   <div><strong>Legacy dictation files</strong><p>Handy replaces Deck’s bundled Whisper engine. Your previous model and language settings do not configure Handy. Removing old files is optional.</p>
    {cleanupNote&&<p role="status">{cleanupNote}</p>}</div>
   <button ref={previewButton} type="button" disabled={busy} onClick={()=>cleanup()}>Preview cleanup</button>
  </div>
  {confirmInstall&&<ConfirmDialog cancel={()=>{
   setConfirmInstall(false);
   installButton.current?.focus({preventScroll:true});
  }} confirm={()=>performSetup('install')}/>}
  {preview&&<ConfirmDialog preview={preview} cancel={()=>{
   setPreview(undefined);
   previewButton.current?.focus({preventScroll:true});
  }} confirm={()=>cleanup(preview.token)}/>}
 </section>;
}
