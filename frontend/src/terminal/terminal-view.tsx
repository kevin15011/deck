import React, {useEffect, useLayoutEffect, useRef, useState} from 'react';
import {hostRequest} from '../api';
import {TerminalRepair} from './terminal-settings';
import {MobileSheet} from '../app-mobile';
import {NavigationIcon} from '../navigation-icon';
import {DirectoryInput} from '../directory-input';
import {terminalEndpoint,type useTerminalInventory,type TerminalExit,type TerminalInfo} from './inventory';
import {SavedActions,type ProjectDirectory} from './terminal-actions';
import {TerminalScreen,type TerminalScreenHandle} from './terminal-screen';
import {terminalPasteTarget,type PasteRequest} from './bridges';
import type {TerminalSize} from './emulator';

const endpoint=terminalEndpoint;

function terminalLabel(item:TerminalInfo){
 return item.actionName || item.cwd.split('/').filter(Boolean).at(-1) || '/';
}

function exitLabel(exit:TerminalExit){
 if(exit.code===0)return 'Exited (0)';
 if(exit.code!==null)return 'Failed (exit '+exit.code+')';
 return exit.signal===null?'Failed':'Stopped (signal '+exit.signal+')';
}

export default function TerminalView({project,projects,inventory,pasteRequest,onPasteHandled,onOutput,selection,mobile}:{
 mobile?:{active:boolean};
 project?:ProjectDirectory;projects?:ReadonlyMap<string,string>;
 inventory:ReturnType<typeof useTerminalInventory>;
 selection?:{id?:string;set:(id:string|undefined)=>void};
 pasteRequest?:PasteRequest;onPasteHandled?:(id:number)=>void;onOutput?:(output:string)=>void;
}){
 const {items,setItems,refresh,accessError}=inventory;
 const [cwd,setCwd]=useState('');
 const [localSelection,setLocalSelection]=useState<string>();
 const selectedId=selection?selection.id:localSelection;
 const setSelectedId=selection?.set??setLocalSelection;
 const [pending,setPending]=useState(false);
 const [launch,setLaunch]=useState<{actionName?:string;measure:(size:TerminalSize|undefined)=>void}>();
 const [clearCount,setClearCount]=useState(0);
 const [error,setError]=useState('');
 const [showDirectory,setShowDirectory]=useState(false);
 const [showActions,setShowActions]=useState(false);
 const [showMenu,setShowMenu]=useState(false);
 const [statusHost,setStatusHost]=useState<HTMLSpanElement|null>(null);
 const [pasteTarget,setPasteTarget]=useState<{id:string;request:PasteRequest}>();
 const handled=useRef<number>(0);
 const screen=useRef<TerminalScreenHandle>(null);
 const activeTab=useRef<HTMLButtonElement>(null);
 const visible=items?.filter(item=>!project||project.id===item.projectId)??[];
 const selected=visible.find(item=>item.id===selectedId)??visible.find(item=>!item.exit)??visible[0];
 const actionName=launch?launch.actionName:selected?.actionName;
 const exit=launch?undefined:selected?.exit;
 const showDirectoryForm=!project&&!launch&&(!selected||showDirectory);

 useLayoutEffect(()=>{
  const tab=activeTab.current;
  const list=tab?.parentElement;
  if(!mobile?.active||!tab||!list)return;
  function revealTab(tab:HTMLButtonElement,list:HTMLElement){
   const item=tab.getBoundingClientRect(),view=list.getBoundingClientRect();
   if(item.left<view.left)list.scrollLeft+=item.left-view.left;
   else if(item.right>view.right)list.scrollLeft+=item.right-view.right;
  }
  revealTab(tab,list);
  const observer=new ResizeObserver(()=>revealTab(tab,list));
  observer.observe(list);
  observer.observe(tab);
  return()=>observer.disconnect();
 },[mobile?.active,selected?.id]);

 async function create(actionId?:string, projectId=project?.id, actionName?:string){
  setPending(true);setError('');
  try{
   const size=await new Promise<TerminalSize|undefined>(measure=>setLaunch({actionName,measure}));
   if(!size)return;
   const item=await hostRequest('POST',endpoint,{cwd:projectId?undefined:cwd||undefined,projectId,actionId,...size}) as TerminalInfo;
   setSelectedId(item.id);setClearCount(0);
   setItems(previous=>[...(previous??[]).filter(existing=>existing.id!==item.id),item]);
   refresh();
   setShowDirectory(false);
   setShowActions(false);
   return item.id;
  }catch(e){
   if(actionId)throw e;
   setError((e as Error).message);
  }
  finally{setLaunch(undefined);setPending(false);}
 }

 useEffect(()=>{
  if(!pasteRequest||!onPasteHandled||!items||pending||handled.current===pasteRequest.id)return;
  handled.current=pasteRequest.id;
  const target=terminalPasteTarget(selected,visible);
  if(target){
   setSelectedId(target.id);
   setPasteTarget({id:target.id,request:pasteRequest});
  }else{
   void create().then(id=>{
    if(id)setPasteTarget({id,request:pasteRequest});
    else onPasteHandled(pasteRequest.id);
   });
  }
  // A click has one target, even while the inventory poll replaces objects.
 },[pasteRequest,items,pending]);

 async function manage(action:'clear'|'close'){
  if(!selected)return;
  const {id,exit}=selected;
  if(action==='close'&&!exit&&!window.confirm('Close this terminal and end any work running in it?'))return;
  setPending(true);setError('');
  try{
   if(action==='clear'){
    await hostRequest('POST',endpoint+'/'+id+'/clear');
    setClearCount(n=>n+1);
   }else{
    await hostRequest('DELETE',endpoint+'/'+id);
    setSelectedId(undefined);
    setItems(previous=>previous?.filter(item=>item.id!==id));
    refresh();
   }
  }catch(e){setError((e as Error).message);refresh();}
  finally{setPending(false);}
 }

 function sendOutput(){
  const output=screen.current?.output();
  if(output?.trim()){setError('');onOutput?.(output);}
  else setError('This terminal has no output to copy.');
 }

 const terminalCommands = selected && <>
  {onOutput&&<button type="button" className="quiet" title="Send output to chat" aria-label="Send output to chat"
   onClick={()=>{setShowMenu(false);sendOutput();}}>{mobile?'Send output to chat':'↗'}</button>}
  <button type="button" className="quiet" disabled={pending} title="Clear scrollback"
   onClick={()=>{setShowMenu(false);void manage('clear');}}>Clear</button>
  <button type="button" className="quiet" disabled={pending} title="Close terminal"
   onClick={()=>{setShowMenu(false);void manage('close');}}>Close</button>
 </>;
 return <section className="terminal-view" data-mobile-terminal={mobile ? '' : undefined} aria-label={project?'Project terminals':'Host terminals'}>
  {!items&&(accessError?<TerminalRepair message={accessError} onRepaired={refresh}/>:<p role="status" className="terminal-notice">Loading terminals…</p>)}
  {items&&<>
   <div className="terminal-toolbar">
    {!!visible.length&&<div className="terminal-list" role="group" aria-label="Open terminals">
     {visible.map((item,index)=>{
      const base=project?terminalLabel(item):item.actionName||item.cwd;
      const duplicate=project&&visible.slice(0,index).filter(other=>terminalLabel(other)===base).length;
      return <button key={item.id} ref={selected?.id===item.id ? activeTab : undefined}
       type="button" className="quiet" aria-pressed={selected?.id===item.id}
       disabled={pending} onClick={()=>{setSelectedId(item.id);setClearCount(0);}} title={item.cwd}>
       <span>{base}{duplicate?' #'+(duplicate+1):''}</span>
       {item.waiting&&<small className="terminal-badge" data-state="waiting" aria-label="Waiting for input" title="Waiting for input">Input</small>}
       {item.exit&&<small className="terminal-badge" data-state={item.exit.code===0?'success':'failure'}>
        {exitLabel(item.exit)}
       </small>}
      </button>;
     })}
    </div>}
    <button type="button" className="quiet terminal-add" disabled={pending} aria-label="New terminal" title={project?'New terminal at project root':'New terminal'}
     aria-expanded={project?undefined:showDirectoryForm} onClick={()=>{if(project)void create();else setShowDirectory(open=>!open);}}>
     {project?'+':'+ New terminal'}
    </button>
    {!mobile&&<button type="button" className="quiet" aria-haspopup="dialog" aria-expanded={showActions} onClick={()=>setShowActions(open=>!open)}>Actions</button>}
    <div className="terminal-actions">
     <span ref={setStatusHost}/>
     {mobile ? <button type="button" className="quiet terminal-more" aria-label="Terminal options"
      aria-haspopup="dialog" aria-expanded={showMenu} onClick={()=>setShowMenu(true)}><NavigationIcon kind="more"/></button>
      : terminalCommands}
    </div>
   </div>
   {mobile?.active&&showMenu&&<MobileSheet title="Terminal options" onClose={()=>setShowMenu(false)}>
    <div className="terminal-option-list">
     <button type="button" className="quiet" aria-haspopup="dialog" onClick={()=>{setShowMenu(false);setShowActions(true);}}>Actions</button>
     {terminalCommands}
    </div>
   </MobileSheet>}
   {showDirectoryForm&&<div className="terminal-tools">
    <form onSubmit={event=>{event.preventDefault();void create();}}>
     <DirectoryInput label="Working directory" allowTypedPath compact value={cwd} onChange={setCwd} disabled={pending}/>
     <button type="submit" disabled={pending}>Open terminal</button>
    </form>
   </div>}
   {showActions&&<SavedActions project={project} projects={projects} pending={pending} run={create} onClose={()=>setShowActions(false)}/>}
   {error&&<p role="alert" className="error">{error}</p>}
   {actionName&&<header className="terminal-run-status">
    <strong title={actionName}>{actionName}</strong>
    <span role="status" data-state={exit?exit.code===0?'success':'failure':'running'}>
     {exit?exitLabel(exit):launch?'Starting…':'Running…'}
     {exit?.durationMs!==undefined&&' · '+(exit.durationMs<1000?exit.durationMs+' ms':(exit.durationMs/1000).toFixed(1)+' s')}
    </span>
   </header>}
   {launch||selected?<TerminalScreen key={launch?'launch':selected?.id} ref={screen} id={launch?undefined:selected?.id}
     mobileVisible={mobile?.active} clearCount={launch?0:clearCount} statusHost={statusHost} onMeasure={launch?.measure} onExit={refresh}
     pasteRequest={!launch&&pasteTarget?.id===selected?.id?pasteTarget?.request:undefined} onPasteHandled={id=>{
      setPasteTarget(target=>target?.request.id===id?undefined:target);
      onPasteHandled?.(id);
     }}/>
    :<p className="terminal-notice">No open terminals.</p>}
  </>}
 </section>;
}
