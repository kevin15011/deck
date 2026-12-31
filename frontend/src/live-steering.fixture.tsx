import React from 'react';
import {createRoot} from 'react-dom/client';
import {flushSync} from 'react-dom';
import {useLiveSteering} from './live-steering';
import {renderConversationRow} from './conversation-row';
import type {Receipt} from './api';

function Probe({owner,receipt}:{owner:string;receipt:Receipt}){
 const live=useLiveSteering(owner,[receipt]);
 return <>
  <output>{live.notice}</output>
  {renderConversationRow({receipt} as Parameters<typeof renderConversationRow>[0],{
   connected:true,receipts:[receipt],visibleReplies:[],transcript:{current:null},
  } as unknown as Parameters<typeof renderConversationRow>[1])}
 </>;
}

const root=createRoot(document.body);
Object.assign(window,{show:(owner:string,receipt:Receipt)=>{
 flushSync(()=>root.render(<Probe owner={owner} receipt={receipt}/>));
}});
