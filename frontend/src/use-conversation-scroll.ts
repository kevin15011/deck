import {useCallback,useEffect,useLayoutEffect,useRef,useState,type RefObject} from 'react';
import {restoreTranscriptPosition} from './transcript-scroll';
import type {Workspace} from './api';
import type {ContentMode} from './preferences';

type ConversationScrollOptions={
 transcript:RefObject<HTMLElement|null>;
 following:RefObject<boolean>;
 composerDock:RefObject<HTMLDivElement|null>;
 composerWrap:RefObject<HTMLDivElement|null>;
 conversationFloat:RefObject<HTMLDivElement|null>;
 permissionDock:RefObject<HTMLDivElement|null>;
 selected:string;
 w:Workspace|undefined;
 tab:string;
 contentMode:ContentMode;
 settingsOpen:boolean;
 historyReady:boolean;
};

export function useConversationScroll({
 transcript,following,composerDock,composerWrap,conversationFloat,permissionDock,
 selected,w,tab,contentMode,settingsOpen,historyReady,
}:ConversationScrollOptions){
 const [jumpToken,setJumpToken]=useState(0),[awayFromLatest,setAwayFromLatest]=useState(false);
 const newestRef=useRef(true),gapRef=useRef(false),syncRef=useRef<()=>void>(undefined);
 const followTranscript=useCallback(()=>{
  const view=transcript.current;
  if(following.current&&view?.getClientRects().length)restoreTranscriptPosition(view,view.scrollHeight-view.clientHeight);
 },[]);
 useLayoutEffect(followTranscript,[followTranscript,selected,w,tab,contentMode,settingsOpen,historyReady]);
 useEffect(()=>{
  const view=transcript.current;
  if(!view)return;
  let frame=0;
  const sync=()=>{cancelAnimationFrame(frame);frame=requestAnimationFrame(()=>{
   const hidden=!view.getClientRects().length;
   // Logical latest matters as much as geometry: the bottom of an older window or history gap is not the newest row.
   setAwayFromLatest(!hidden&&(!newestRef.current||gapRef.current||!following.current&&view.scrollHeight-view.scrollTop-view.clientHeight>48));
  });};
  const events=['scroll','wheel','keydown','touchmove','pointerup'] as const;
  events.forEach(name=>view.addEventListener(name,sync,{passive:true}));
  const observer=new ResizeObserver(sync);
  observer.observe(view);
  if(view.firstElementChild)observer.observe(view.firstElementChild);
  syncRef.current=sync;sync();
  return()=>{syncRef.current=undefined;cancelAnimationFrame(frame);events.forEach(name=>view.removeEventListener(name,sync));observer.disconnect();};
 },[selected,tab,contentMode,historyReady]);
 useLayoutEffect(()=>{
  const dock=composerDock.current,column=composerWrap.current,pane=dock?.parentElement,stack=conversationFloat.current,permissions=permissionDock.current;
  if(!dock||!column||!pane||!stack)return;
  const measure=()=>{
   const height=dock.getBoundingClientRect().height,width=column.getBoundingClientRect().width;
   if(!height||!width)return;
   const heightValue=`${height}px`,widthValue=`${width}px`;
   if(pane.style.getPropertyValue('--composer-column-width')!==widthValue)pane.style.setProperty('--composer-column-width',widthValue);
   const permissionHeight=permissions?.getBoundingClientRect().height??0;
   const permissionValue=permissionHeight?permissionHeight+'px':'0px';
   if(pane.style.getPropertyValue('--permission-dock-height')!==permissionValue)pane.style.setProperty('--permission-dock-height',permissionValue);
   const floatValue=`${stack.getBoundingClientRect().height}px`;
   if(pane.style.getPropertyValue('--composer-height')!==heightValue)pane.style.setProperty('--composer-height',heightValue);
   if(pane.style.getPropertyValue('--conversation-float-height')!==floatValue)pane.style.setProperty('--conversation-float-height',floatValue);
   followTranscript();
  };
  measure();
  const observer=new ResizeObserver(measure);
  observer.observe(dock);observer.observe(column);observer.observe(stack);if(permissions)observer.observe(permissions);
  return()=>observer.disconnect();
 },[selected,tab,contentMode,settingsOpen,followTranscript]);

 function onNewest(newest:boolean){
  if(newestRef.current!==newest){newestRef.current=newest;syncRef.current?.();}
 }
 function onGap(gap:boolean){
  if(gapRef.current!==gap){gapRef.current=gap;syncRef.current?.();}
 }
 function jumpToLatest(){
  following.current=true;setJumpToken(v=>v+1);setAwayFromLatest(false);
 }

 return {jumpToken,awayFromLatest,followTranscript,onNewest,onGap,jumpToLatest};
}
