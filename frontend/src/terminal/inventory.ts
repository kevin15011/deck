import {useEffect, useState} from 'react';
import {hostRequest} from '../api';

export const terminalEndpoint='/api/terminals';
export type TerminalExit={code:number|null;signal:number|null;durationMs?:number};
export type TerminalInfo={
 id:string;cwd:string;projectId:string|null;busy:boolean;
 waiting?:boolean;exit?:TerminalExit|null;actionName?:string|null;
};

export function countOpenTerminals(items:readonly TerminalInfo[] = [], projectId?:string){
 return items.filter(item=>!item.exit&&(projectId===undefined||item.projectId===projectId)).length;
}

export function useTerminalInventory(enabled:boolean, owner?:string){
 const [items,setItems]=useState<TerminalInfo[]>();
 const [accessError,setAccessError]=useState('');
 const [refresh,setRefresh]=useState(0);
 useEffect(()=>{
  if(!enabled)return;
  const abort=new AbortController();
  let timer:ReturnType<typeof setTimeout>;
  async function list(){
   try{
    const result=await hostRequest('GET',terminalEndpoint,undefined,abort.signal) as {terminals:TerminalInfo[]};
    if(abort.signal.aborted)return;
    setItems(result.terminals);
    setAccessError('');
   }catch(e){
    if(!abort.signal.aborted){setItems(undefined);setAccessError((e as Error).message);}
   }
   if(!abort.signal.aborted)timer=setTimeout(list,2500);
  }
  void list();
  return ()=>{abort.abort();clearTimeout(timer);};
 },[enabled,owner,refresh]);
 return {items:enabled?items:undefined,accessError,setItems,refresh:()=>setRefresh(n=>n+1)};
}
