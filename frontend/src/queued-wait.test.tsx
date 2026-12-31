import React from 'react';
import {expect,test} from 'bun:test';
import {renderToStaticMarkup} from 'react-dom/server';
import type {Receipt} from './api';
import {renderConversationRow} from './conversation-row';
import {ProcessingProgress} from './processing-progress';

const detail='Waiting for a Lead slot (2/2 occupied by Payments, Reports). Will start automatically when a slot is released.';
const receipt={id:'queued-input',session:'waiting',phase:'queued',detail,prompt:'Continue',text:'',leadImages:[],attachments:[],decisions:[]} as unknown as Receipt;

test('queued conversation identifies the sessions holding Lead slots',()=>{
 const row=renderConversationRow({key:receipt.id,receipt},{
  receipts:[receipt],connected:true,memberActivity:new Map(),visibleReplies:[],replyVisible:true,
  liveChatVisible:false,newLiveSnapshot:false,storageScope:{current:''},transcript:{current:null},
  setPreview:()=>{},setError:()=>{},followTranscript:()=>{},onDisplayed:async()=>{},
 });
 expect(renderToStaticMarkup(row)).toContain(detail);
});

test('progress announces the blocking sessions while queued',()=>{
 const banner=renderToStaticMarkup(<ProcessingProgress rows={[receipt]} connected sending={false}>{null}</ProcessingProgress>);
 expect(banner).toContain(detail);
});
