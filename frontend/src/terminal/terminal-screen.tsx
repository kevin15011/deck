import React, {useEffect, useEffectEvent, useImperativeHandle, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {terminalPaste,TerminalPasteNeedsMode,type PasteRequest} from './bridges';
import {Terminal} from '@xterm/xterm';
import {FitAddon} from '@xterm/addon-fit';
import {fitTerminal,openTerminal,terminalOptions,terminalTheme,type TerminalSize} from './emulator';

type Connection = 'connecting'|'attached'|'occupied'|'disconnected'|'exited'|'taken_over'|'closed';
const encoder=new TextEncoder();
const keys=[
 ['Tab','\t'],['Esc','\x1b'],['↑','\x1b[A'],['↓','\x1b[B'],['←','\x1b[D'],['→','\x1b[C'],
 ['Ctrl+C','\x03'],['Ctrl+D','\x04'],
] as const;
const messages:Record<Connection,string>={
 connecting:'Connecting…',attached:'Connected',occupied:'Connected in another tab or device',
 disconnected:'Disconnected. Reconnect to resume the shell.',exited:'Shell exited.',
 taken_over:'Another tab or device took control of this terminal.',closed:'This terminal was closed.',
};

export type TerminalScreenHandle={output:()=>string};
export function TerminalScreen({id,clearCount,statusHost,ref,pasteRequest,onPasteHandled,onExit,onMeasure,mobileVisible}:{
 mobileVisible?:boolean;
 id?:string;clearCount:number;statusHost:HTMLSpanElement|null;
 ref:React.Ref<TerminalScreenHandle>;pasteRequest?:PasteRequest;onPasteHandled:(id:number)=>void;
 onExit:()=>void;onMeasure?:(size:TerminalSize|undefined)=>void;
}){
 const mobile=mobileVisible!==undefined;
 const screen=useRef<HTMLDivElement>(null);
 const socket=useRef<WebSocket>(null);
 const emulator=useRef<Terminal>(null);
 const modifiers=useRef({ctrl:false,alt:false});
 const [ctrl,setCtrl]=useState(false),[alt,setAlt]=useState(false);
 const [connection,setConnection]=useState<Connection>('connecting');
 const [retry,setRetry]=useState(0);
 const [error,setError]=useState('');
 const [exit,setExit]=useState('');
 const pasteHandled=useRef(0);
 const notifyExit=useEffectEvent(onExit);
 const reconnectIfDisconnected=useEffectEvent(()=>{
  if(connection==='disconnected'&&document.visibilityState==='visible')setRetry(n=>n+1);
 });
 useEffect(()=>{
  if(!mobileVisible)return;
  reconnectIfDisconnected();
  const onVisible=()=>reconnectIfDisconnected();
  document.addEventListener('visibilitychange',onVisible);
  return()=>document.removeEventListener('visibilitychange',onVisible);
 },[mobileVisible]);
 useImperativeHandle(ref,()=>({output(){
  const term=emulator.current;
  if(!term)return '';
  if(term.hasSelection())return term.getSelection();
  const buffer=term.buffer.active;
  const lines=[];
  for(let i=Math.max(0,buffer.baseY+buffer.cursorY-39);i<=buffer.baseY+buffer.cursorY;i++){
   const line=buffer.getLine(i);
   if(line?.isWrapped&&lines.length)lines[lines.length-1]+=line.translateToString(true);
   else if(line)lines.push(line.translateToString(true));
  }
  return lines.join('\n');
 }}),[]);
 function send(data:Uint8Array){
  const ws=socket.current;
  if(ws?.readyState!==WebSocket.OPEN)return false;
  if(ws.bufferedAmount+data.byteLength>1024*1024){
   setError('Terminal input queue is full. Try again when it clears.');
   return false;
  }
  for(let offset=0;offset<data.byteLength;offset+=16*1024){
   ws.send(data.subarray(offset,offset+16*1024));
  }
  return true;
 }
 function input(data:string){
  const {ctrl,alt}=modifiers.current;
  if(ctrl&&/^[a-z@\[\\\]^_ ]$/i.test(data))data=String.fromCharCode(data.toUpperCase().charCodeAt(0)&31);
  if(alt)data='\x1b'+data;
  if(ctrl||alt){modifiers.current={ctrl:false,alt:false};setCtrl(false);setAlt(false);}
  send(encoder.encode(data));
 }
 useEffect(()=>{
  if(!screen.current)return;
  const container=screen.current;
  setConnection('connecting');setError('');setExit('');
  const term=new Terminal({...terminalOptions,theme:terminalTheme(container)});
  const fit=new FitAddon();
  emulator.current=term;
  term.loadAddon(fit);
  openTerminal(term,container);
  function applyTheme(){
   const theme=terminalTheme(container);
   term.options.theme=theme;
   container.style.backgroundColor=theme.background??'';
  }
  applyTheme();
  const themeObserver=new MutationObserver(applyTheme);
  themeObserver.observe(container.ownerDocument.documentElement,{attributes:true,attributeFilter:['data-theme']});
  term.attachCustomKeyEventHandler(event=>{
   if(event.type!=='keydown'||!event.ctrlKey||event.altKey||event.metaKey||event.key.toLowerCase()!=='c')return true;
   if(!term.hasSelection())return !event.shiftKey;
   const clipboard=navigator.clipboard;
   if(!clipboard){
    if(event.shiftKey)setError('Use your device’s Copy command to copy this selection.');
    return false;
   }
   event.preventDefault();
   void clipboard.writeText(term.getSelection()).catch(()=>{
    setError('Clipboard access was denied. Use your device’s Copy command.');
   });
   return false;
  });

  const ws=id?new WebSocket(new URL('/api/terminals/'+id+'/ws',location.href.replace(/^http/,'ws'))):null;
  socket.current=ws;
  if(ws)ws.binaryType='arraybuffer';
  let alive=true, attached=false;
  let frame=0, fontsReady=false;
  let lastSize:TerminalSize|undefined;
  const attachRetries:ReturnType<typeof setTimeout>[]=[];
  function resize(){
   if(!fontsReady||frame)return;
   frame=requestAnimationFrame(()=>{
    frame=0;
    if(!container.clientWidth||!container.clientHeight)return;
    const size=fitTerminal(term,fit);
    if(!size)return;
    onMeasure?.(size);
    if(attached&&ws?.readyState===WebSocket.OPEN&&(size.cols!==lastSize?.cols||size.rows!==lastSize.rows)){
     ws.send(JSON.stringify({type:'resize',...size}));
     lastSize=size;
    }
   });
  }
  const observer=new ResizeObserver(resize);
  observer.observe(container);
  void container.ownerDocument.fonts.ready.then(()=>{
   if(!alive)return;
   fontsReady=true;
   resize();
   if(id&&!mobile)term.focus();
  });
  const typed=term.onData(data=>{if(attached)input(data);});
  const binary=term.onBinary(data=>{
   if(attached)send(Uint8Array.from(data,ch=>ch.charCodeAt(0)&255));
  });
  if(ws)ws.onmessage=event=>{
   if(!alive)return;
   if(event.data instanceof ArrayBuffer){term.write(new Uint8Array(event.data));return;}
   try{
    const message=JSON.parse(event.data);
    if(message.type==='status'&&message.state==='attached'){attached=true;setConnection('attached');resize();}
    if(message.type==='status'&&message.state==='occupied'){
     setConnection('occupied');
     for(const delay of [50,180,500])attachRetries.push(setTimeout(()=>{
      if(alive&&!attached&&ws.readyState===WebSocket.OPEN)ws.send(JSON.stringify({type:'attach'}));
     },delay));
    }
    if(message.type==='status'&&(message.state==='taken_over'||message.state==='closed')){
     attached=false;
     setConnection(message.state);
    }
    if(message.type==='exit'){
     attached=false;
     setExit(typeof message.status?.code==='number'?'Shell exited with code '+message.status.code+'.':'Shell exited.');
     setConnection('exited');
     notifyExit();
    }
   }catch{/* Only terminal protocol messages affect the connection status. */}
  };
  if(ws)ws.onclose=()=>{if(alive){attached=false;setConnection(previous=>previous==='exited'||previous==='taken_over'||previous==='closed'?previous:'disconnected');}};
  return ()=>{
   alive=false;
   socket.current=null;emulator.current=null;
   cancelAnimationFrame(frame);
   onMeasure?.(undefined);
   attachRetries.forEach(timer=>clearTimeout(timer));
   ws?.close();observer.disconnect();themeObserver.disconnect();typed.dispose();binary.dispose();term.dispose();
  };
 },[id,retry,onMeasure,mobile]);
 useEffect(()=>{
  if(clearCount)emulator.current?.write('\x1b[3J');
 },[clearCount]);
 const finishPaste=useEffectEvent(onPasteHandled);
 useEffect(()=>{
  if(!pasteRequest||pasteHandled.current===pasteRequest.id)return;
  if(connection==='connecting'||connection==='occupied')return;
  const deadline=performance.now()+1500;
  let timer:ReturnType<typeof setTimeout>|undefined;
  function apply(request:PasteRequest){
   try{
    const term=emulator.current;
    if(connection!=='attached'||!term)throw new Error('Connect to this terminal before pasting the snippet.');
    const text=terminalPaste(request.snippet,term.modes.bracketedPasteMode);
    setError('');
    if(send(encoder.encode(text)))term.focus();
   }catch(e){
    // Attachment can precede the shell enabling bracketed paste on a new PTY.
    if(e instanceof TerminalPasteNeedsMode&&performance.now()<deadline){
     timer=setTimeout(()=>apply(request),50);
     return;
    }
    setError((e as Error).message);
   }
   pasteHandled.current=request.id;
   finishPaste(request.id);
  }
  apply(pasteRequest);
  return ()=>clearTimeout(timer);
 },[connection,pasteRequest]);
 async function paste(){
  try{
   const value=await navigator.clipboard.readText();
   emulator.current?.paste(value);
   emulator.current?.focus();
  }catch{setError('Clipboard access was denied. Use your device’s Paste command.');}
 }
 return <div className="terminal-screen" data-connection={mobile?connection:undefined}>
  {id&&statusHost&&createPortal(<span className="terminal-connection-dot" data-connected={connection==='attached'} title={messages[connection]}>
   <span className="sr-only" role="status">{connection==='exited'?exit:messages[connection]}</span>
  </span>,statusHost)}
  {connection!=='attached'&&connection!=='connecting'&&connection!=='exited'&&<div className="terminal-connection">
   <span>{messages[connection]}</span>
   {connection==='occupied'&&<button type="button" className="quiet" onClick={()=>socket.current?.send(JSON.stringify({type:'takeover'}))}>Take control</button>}
   {(connection==='disconnected'||connection==='taken_over')&&<button type="button" className="quiet" onClick={()=>setRetry(n=>n+1)}>Reconnect</button>}
  </div>}
  <div className="terminal-emulator" ref={screen}/>
  <div className="terminal-keys" role="group" aria-label="Terminal keys">
   <button type="button" disabled={connection!=='attached'} aria-pressed={ctrl} onClick={()=>{modifiers.current.ctrl=!ctrl;setCtrl(!ctrl);emulator.current?.focus();}}>Ctrl</button>
   <button type="button" disabled={connection!=='attached'} aria-pressed={alt} onClick={()=>{modifiers.current.alt=!alt;setAlt(!alt);emulator.current?.focus();}}>Alt</button>
   {keys.map(([label,sequence])=><button type="button" disabled={connection!=='attached'} key={label} onClick={()=>{input(sequence);emulator.current?.focus();}}>{label}</button>)}
   <button type="button" disabled={connection!=='attached'} onClick={()=>void paste()}>Paste</button>
  </div>
  {error&&<p role="alert" className="error">{error}</p>}
 </div>;
}
