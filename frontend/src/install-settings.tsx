import React,{useId,useLayoutEffect,useRef,useState} from 'react';
import {macDeckShortcut} from './install-shortcut';

type InstallChoice={outcome:'accepted'|'dismissed'};
type InstallPromptEvent=Event & {
 prompt:()=>Promise<InstallChoice|void>;
 userChoice?:Promise<InstallChoice>;
};

// Authentication can delay the first React commit. Capture the one-use event
// as soon as this module loads, then hand it over to the mounted application.
let earlyPrompt:InstallPromptEvent|null=null;
function retainEarlyPrompt(event:Event){
 const candidate=event as InstallPromptEvent;
 if(typeof candidate.prompt!=='function')return;
 event.preventDefault();
 earlyPrompt=candidate;
}
if(typeof window!=='undefined')window.addEventListener('beforeinstallprompt',retainEarlyPrompt);

function browserOptions(){
 const {userAgent:ua,platform,maxTouchPoints}=navigator;
 const ios=/iPad|iPhone|iPod/.test(ua)||(platform==='MacIntel'&&maxTouchPoints>1);
 const mobile=ios||/Android|Mobile|Tablet/i.test(ua);
 const mac=!mobile&&(/Macintosh|Mac OS X/i.test(ua)||/^Mac/i.test(platform));
 const windows=/Windows|Win32|Win64/i.test(ua);
 const firefox=/Firefox|FxiOS|\bZen\b/i.test(ua);
 let hint:string;
 if(ios)hint='In Safari, tap Share, then Add to Home Screen.';
 else if(mobile)hint='Open the browser menu and choose Install app or Add to Home screen, if available.';
 else if(firefox)hint='In Firefox or Zen, right-click the Deck tab and choose Pin Tab.'+
  (windows?' In Firefox on Windows, look for the web app button in the address bar.':'');
 else if(mac&&/Safari/.test(ua)&&!/Chrome|Chromium|Edg/.test(ua))hint='In Safari, choose File → Add to Dock.';
 else if(/Chrome|Chromium|Edg/.test(ua))hint='In Chrome or Edge, look for the install icon in the address bar or the install option in the browser menu.';
 else hint='Check the browser menu for an install option or pin this tab for quick access.';
 return {mac,hint};
}

function downloadMacShortcut(){
 const shortcut=macDeckShortcut(location.href);
 if(!shortcut)return 'This address cannot be saved as a shortcut.';
 const link=document.createElement('a');
 let url:string|undefined;
 try{
  url=URL.createObjectURL(new Blob([shortcut.content],{type:shortcut.mime}));
  link.href=url;
  link.download=shortcut.filename;
  document.body.appendChild(link);
  link.click();
  return 'Download started. Move Deck.webloc to your desktop or Dock.';
 }catch{
  return 'Your browser could not start the download.';
 }finally{
  link.remove();
  if(url)setTimeout(URL.revokeObjectURL.bind(URL),1000,url);
 }
}

type InstallNavigator=Navigator & {standalone?:boolean;install?:()=>Promise<unknown>};

export function useInstallDeck(){
 const promptEvent=useRef<InstallPromptEvent|null>(null);
 const prompting=useRef(false);
 const [installed,setInstalled]=useState(false);
 const [standalone,setStandalone]=useState(false);
 const [canPrompt,setCanPrompt]=useState(false);
 const [pending,setPending]=useState(false);
 const [status,setStatus]=useState('');
 const [showHelp,setShowHelp]=useState(false);

 useLayoutEffect(()=>{
  const display=matchMedia('(display-mode: standalone)');
  const browser=navigator as InstallNavigator;
  const syncDisplay=()=>{
   const active=display.matches||browser.standalone===true;
   setStandalone(active);
   if(active){
    promptEvent.current=null;
    setShowHelp(false);
   }
   setCanPrompt(!active&&(!!promptEvent.current||typeof browser.install==='function'));
  };
  const capture=(event:Event)=>{
   const candidate=event as InstallPromptEvent;
   if(typeof candidate.prompt!=='function')return;
   event.preventDefault();
   promptEvent.current=candidate;
   setStatus('');
   syncDisplay();
  };
  const markInstalled=()=>{
   promptEvent.current=null;
   setInstalled(true);
   setShowHelp(false);
   setStatus('');
  };
  window.removeEventListener('beforeinstallprompt',retainEarlyPrompt);
  if(earlyPrompt){
   promptEvent.current=earlyPrompt;
   earlyPrompt=null;
  }
  syncDisplay();
  window.addEventListener('beforeinstallprompt',capture);
  window.addEventListener('appinstalled',markInstalled);
  display.addEventListener('change',syncDisplay);
  return ()=>{
   window.removeEventListener('beforeinstallprompt',capture);
   window.removeEventListener('appinstalled',markInstalled);
   display.removeEventListener('change',syncDisplay);
  };
 },[]);

 function toggleHelp(){
  setStatus('');
  setShowHelp(open=>!open);
 }

 async function activate(){
  if(installed||standalone||prompting.current)return;
  const event=promptEvent.current;
  const browser=navigator as InstallNavigator;
  promptEvent.current=null;
  prompting.current=true;
  setCanPrompt(false);
  setStatus('');
  setShowHelp(false);
  setPending(true);
  try{
   // Both prompt APIs require a direct user gesture.
   if(event){
    const result=await event.prompt();
    const choice=result??await event.userChoice;
    if(choice?.outcome==='accepted'){
     setStatus('Installation accepted. Look for Deck in your apps.');
     return;
    }
    setStatus(choice?.outcome==='dismissed'?'Installation dismissed.':'Installation was not confirmed.');
   }else if(typeof browser.install==='function'){
    await browser.install();
    setInstalled(true);
    return;
   }
   setShowHelp(true);
  }catch{
   setStatus('Your browser could not install Deck. Try the options below.');
   setShowHelp(true);
  }finally{
   prompting.current=false;
   setPending(false);
   setCanPrompt(!!promptEvent.current||typeof browser.install==='function');
  }
 }

 return {installed:installed||standalone,canPrompt,pending,status,showHelp,activate,toggleHelp};
}

export function InstallSettings({install}:{install:ReturnType<typeof useInstallDeck>}){
 const {installed,canPrompt,pending,status,showHelp,activate,toggleHelp}=install;
 const panelId=useId();
 const [shortcutStatus,setShortcutStatus]=useState('');
 const options=showHelp&&!installed?browserOptions():null;
 return <div className="settings-card" data-setting-id="install-deck">
  <div className="settings-row">
   <div>
    <h3>Install Deck</h3>
    <p>{canPrompt||pending||installed?'Open Deck as an app on this device.':'Choose how to open Deck from this browser.'}</p>
    <div role="status">
     {installed?<p>Deck is installed on this device.</p>:<>
      {(pending||status)&&<p>{pending?'Waiting for your browser’s install prompt…':status}</p>}
     </>}
    </div>
   </div>
   <div className="settings-row-actions">
    {installed?<button type="button" className="quiet settings-primary" disabled>Installed</button>:<>
     {(canPrompt||pending)&&<button type="button" className="quiet settings-primary" disabled={pending} onClick={()=>void activate()}>Install</button>}
     <button type="button" className={canPrompt||pending?'quiet':'quiet settings-primary'} disabled={pending} aria-expanded={showHelp} aria-controls={panelId} onClick={()=>{setShortcutStatus('');toggleHelp()}}>
      {showHelp?'Hide options':'Install options'}
     </button>
    </>}
   </div>
  </div>
  {!installed&&<div id={panelId} className="settings-footer" role="region" aria-label="Installation options" hidden={!showHelp}>
   {options&&<>
    {!window.isSecureContext&&<p>To install a web app, open Deck over HTTPS or on localhost.</p>}
    <p>{options.hint}</p>
    {options.mac&&macDeckShortcut(location.href)&&<div className="settings-row settings-tool-row">
     <div>
      <h5>Mac shortcut</h5>
      <p>Opens Deck in your default browser while the host is running. You may need to sign in again.</p>
      {shortcutStatus&&<p role="status">{shortcutStatus}</p>}
     </div>
     <button type="button" className="quiet" onClick={()=>setShortcutStatus(downloadMacShortcut())}>Download Deck.webloc</button>
    </div>}
   </>}
  </div>}
 </div>;
}
