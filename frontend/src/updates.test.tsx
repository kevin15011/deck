import React from 'react';
import {expect,test} from 'bun:test';
import {renderToStaticMarkup} from 'react-dom/server';
import {requestUpdate,updateStatus,type UpdateAction,type UpdateStatus} from './api';
import {UpdateIndicator,UpdateSettings} from './updates';

const release={version:'2.1.0',build_id:'candidate-build',published_at:1};
const running:UpdateStatus={
 version:'2.0.0',build_id:'running-build',boot_id:'boot',status:'up_to_date',configured:true,
 available:null,staged:null,deferred:false,busy:false,busy_sessions:[],last_error:null,recovery:null,
};
const available:UpdateStatus={...running,status:'available',available:release};
const staged:UpdateStatus={...available,status:'staged',staged:release};

type Control=React.ReactElement<{children?:React.ReactNode;disabled?:boolean;onClick?:()=>void}>;
function buttons(node:React.ReactNode):Control[]{
 return React.Children.toArray(node).flatMap(child=>{
  if(!React.isValidElement<Control['props']>(child))return [];
  return child.type==='button'?[child]:buttons(child.props.children);
 });
}

test('the header opens Application for available and deferred staged updates',()=>{
 let opened=0;
 const header=(status:UpdateStatus)=>UpdateIndicator({status,onOpen:()=>opened++});
 expect(header(running)).toBeNull();
 for(const [status,label] of [[available,'Update available'],[{...staged,deferred:true},'Update ready']] as const){
  const [button]=buttons(header(status));
  expect(button.props.children).toBe(label);
  button.props.onClick?.();
 }
 expect(opened).toBe(2);
});

test('the Application panel enables check, download, restart and defer at the right boundaries',()=>{
 const actions:UpdateAction[]=[];
 const controls=(status:UpdateStatus)=>buttons(UpdateSettings({status,act:action=>actions.push(action)}));
 const invoke=(status:UpdateStatus,label:string)=>{
  const control=controls(status).find(item=>item.props.children===label)!;
  expect(control.props.disabled).toBe(false);
  control.props.onClick?.();
 };
 invoke(available,'Check for updates');
 invoke(available,'Download update');
 invoke(staged,'Restart now');
 invoke(staged,'Later');
 expect(actions).toEqual(['check','stage','activate','defer']);
 const busy={...staged,busy:true,busy_sessions:['s1']};
 expect(controls(busy).find(item=>item.props.children==='Restart now')?.props.disabled).toBe(true);
 const deferred={...staged,deferred:true};
 expect(controls(deferred).find(item=>item.props.children==='Later')?.props.disabled).toBe(true);
 expect(controls(deferred).find(item=>item.props.children==='Restart now')?.props.disabled).toBe(false);
 const failed={...busy,status:'failed' as const,last_error:'Candidate startup failed',recovery:'Previous build restored'};
 const view=renderToStaticMarkup(<UpdateSettings status={failed} act={()=>{}} sessionNames={new Map([['s1','Release work']])}/>);
 for(const value of [running.version,release.version,'Release work',failed.last_error,failed.recovery])expect(view).toContain(value);
});

test('update actions use host-wide endpoints and malformed status cannot enable controls',async()=>{
 const original=globalThis.fetch;
 const requests:{path:string;method:string|undefined}[]=[];
 globalThis.fetch=(async (input,init)=>{
  requests.push({path:String(input),method:init?.method});
  return Response.json(String(input)==='/api/update'?{...running,busy_sessions:['s1',123]}:{accepted:true});
 }) as typeof fetch;
 try{
  await expect(updateStatus()).rejects.toThrow('Invalid update status');
  for(const action of ['check','stage','defer','activate'] as const)await requestUpdate(action);
  expect(requests).toEqual([
   {path:'/api/update',method:'GET'},
   ...['check','stage','defer','activate'].map(action=>({path:'/api/update/'+action,method:'POST'})),
  ]);
 }finally{globalThis.fetch=original;}
});

test('restart progress and rollback remain discoverable without a staged build',()=>{
 for(const status of ['activating','failed'] as const){
  let opened=false;
  const [control]=buttons(UpdateIndicator({status:{...running,status},onOpen:()=>{opened=true;}}));
  control?.props.onClick?.();
  expect(opened).toBe(true);
 }
});
