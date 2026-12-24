import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {test,expect} from 'bun:test';
import {decisionPresentation} from './presentation';
import {Review} from './review';
import type {Decision} from './api';
// Protects explicit offered authority and fail-closed consent. Oracle: runtime129
// contract. Fails if unknown/malformed options become consent or suppress deny/once.
export const exact={id:'opaque-exact',kind:'exact',category:'files',label:'This request',description:'Exact material request.',actor:'lead',lifetime:'canonical_session',survives_host_restart:true,revocation:'deck_session'};
export const broader={...exact,id:'opaque-files',kind:'file_set',label:'These files',description:'Operations: update. Files: /project/src/a.ts, /project/src/b.ts. Patch contents may vary.'};
export const policy={version:1,options:[exact,broader],selected_option_id:null,provenance:null,unsupported:[]};
const projection=(p:unknown)=>({version:1,kind:'tool',validated:true,details:{operation:'update',paths:['/project/src/a.ts']},responses:['deny','allow_once','allow_session'],permission_policy:p});
const render=(p:unknown)=>renderToStaticMarkup(<Review d={{id:'decision',revision:7,state:'pending',questions:[],detail:'',presentation:decisionPresentation(projection(p))} as unknown as Decision} connected onError={()=>{}}/>);
test('host offers survive decoding and remain explicit with the qualified scope initially selected',()=>{
 expect((decisionPresentation(projection(policy)) as any)?.permission_policy).toEqual(policy);
 const {selected_option_id,...withoutSelection}=policy;
 expect(permissionPolicy(withoutSelection)?.selected_option_id).toBeNull();
 const html=render(policy);expect(html).toContain('opaque-files');
 expect(html).toContain('value="opaque-files" selected');
 expect(html).toContain('value="opaque-exact"');
});
test('an exact Claude search offer can produce scoped session consent',()=>{
 const offer={...exact,category:'claude_workspace_read'};
 const p=decisionPresentation(projection({...policy,options:[offer]}))?.permission_policy;
 const scope=selectedScope(p,scopeBinding('grep',1,p),null);
 expect(scope?.id).toBe(offer.id);
 expect(consentRequest(7,'response-id',1,{type:'allow_session'},scope?.id).scope_option_id).toBe(offer.id);
});
test('Claude Grep renders Any and attaches it only to explicit session consent',()=>{
 const grepExact={...exact,category:'claude_workspace_read'};
 const any={...grepExact,id:'opaque-workspace-grep',kind:'workspace_grep',label:'Any',description:'Search any pattern within the admitted workspace.'};
 const offer={...policy,options:[grepExact,any]};
 expect(render(offer)).toContain('value="opaque-workspace-grep" selected');
 const p=permissionPolicy(offer)!;
 const binding=scopeBinding('grep',1,p);
 const exactSelection={binding,id:grepExact.id};
 expect(selectedScope(p,binding,exactSelection)?.id).toBe(grepExact.id);
 const scope=selectedScope(p,scopeBinding('new-grep',1,p),exactSelection);
 expect(scope?.id).toBe(any.id);
 for(const response of ['deny','allow_once','allow_session'] as const){
  expect(consentRequest(7,'response-id',1,{type:response},scope?.id).scope_option_id)
   .toBe(response==='allow_session'?any.id:undefined);
 }
});
test('malformed and unsupported policy disables only session consent',()=>{
 for(const p of [null,{}, {...policy,version:2},{...policy,options:[]},{...policy,options:[broader]},
  {...policy,options:[exact,{...broader,kind:'unknown'}]}, {...policy,options:[exact,{...broader,category:'command'}]},
  {...policy,options:[exact,{...broader,description:'Bearer fixture'}]}, {...policy,selected_option_id:'unoffered'},{...policy,unknown_authority:true},{...policy,options:[exact,{...broader,unknown_bound:true}]},
  {...policy,options:[exact,{...broader,id:exact.id}]}, ...['actor','lifetime','description','revocation','survives_host_restart'].map(k=>({...policy,options:[exact,{...broader,[k]:null}]}))]){
  const html=render(p);expect(html).not.toContain('>Allow for this session<');expect(html).toContain('Allow once');expect(html).toContain('Deny');
 }
});

import {PermissionScopeChoice} from './review';
import {scopeBinding,selectedScope,consentRequest,retainConsent} from './permission-selection';
import {permissionPolicy} from './presentation';
// Protects complete selected bounds before the approval action, not a markup
// snapshot. Oracle: each of the four qualified runtime129 scope categories.
test('all selected scope kinds disclose the complete host bounds and lifetime',()=>{
 const choices=[broader,{...broader,id:'folder',kind:'folder',description:'Operations: update under /project/src recursively. No delete.'},
 {...broader,id:'caps',kind:'capability_subset',category:'permissions',description:'Network access: true. Read paths: /project/docs. Write paths: /project/out.'},
 {...broader,id:'argv',kind:'argv_prefix',category:'command',description:'cargo test in /project. Runs project test code. Environment and network stay exact.'}];
 for(const option of choices){
  const p=permissionPolicy({...policy,options:[{...exact,category:option.category},option]})!;expect(p).toBeDefined();
  const key=scopeBinding('d',7,p),selected=selectedScope(p,key,{binding:key,id:option.id})!;expect(selected.id).toBe(option.id);
  const html=renderToStaticMarkup(<><PermissionScopeChoice policy={p} scope={selected} disabled={false} onChange={()=>{}}/><button>Consent</button></>);
  const primary=html.slice(0,html.indexOf('<button>Consent')).replace(/<[^>]+>/g,' ');
  expect(primary).toContain(option.description);expect(primary).toContain('lead');
  for(const meaning of [/this session/,/restarting the app/,/ends when revoked/,/same admitted assignment revision/,/revoke from session permissions/i,/other roles.*separate permission/i])expect(primary).toMatch(meaning);
 }
});
test('selection never follows a changed offer, request or revision and unknown selection fails closed',()=>{
 const p=permissionPolicy(policy)!,key=scopeBinding('d',7,p),selection={binding:key,id:exact.id};
 expect(selectedScope(p,key,selection)?.kind).toBe('exact');
 for(const bound of [scopeBinding('other',7,p),scopeBinding('d',8,p)])expect(selectedScope(p,bound,selection)?.kind).toBe('file_set');
 const exactOnly={...p,options:[p.options[0]]};
 expect(selectedScope(exactOnly,scopeBinding('d',7,exactOnly),selection)?.kind).toBe('exact');
 expect(selectedScope(p,key,{binding:key,id:'unoffered'})).toBeUndefined();
 expect(selectedScope(null,key,selection)).toBeUndefined();
 const historical={...p,selected_option_id:exact.id};
 expect(selectedScope(historical,scopeBinding('d',7,historical),null)?.kind).toBe('file_set');
});
test('opaque selection and UUID remain immutable through retries and uncertain errors',()=>{
 const response={type:'allow_session' as const};
 const first=consentRequest(7,'original-uuid',7,response,broader.id);
 expect(Object.keys(first).sort()).toEqual(['api','command_id','expected_revision','response','scope_option_id']);
 const retry=retainConsent(first,consentRequest(7,'new-unused-uuid',7,response,broader.id));expect(retry).toBe(first);expect(retry.command_id).toBe('original-uuid');
 for(const proposed of [consentRequest(7,'other',7,response,exact.id),consentRequest(7,'other',8,response,broader.id),consentRequest(7,'other',7,{type:'allow_once'})])expect(()=>retainConsent(first,proposed)).toThrow('identity is retained');
 expect(first.scope_option_id).toBe(broader.id);expect(first.command_id).toBe('original-uuid');
 for(const type of ['allow_once','deny','allow_always'] as const)expect(consentRequest(7,'u',7,{type},broader.id)).not.toHaveProperty('scope_option_id');
});
test('automatic AllowOnce is inspected as reused authority, not fresh user consent',()=>{
 for(const provenance of [{kind:'reused_grant',source_decision:'original-decision'},{kind:'intrinsic'}]){
  const d={id:'d',revision:8,state:'settled',questions:[],detail:'',file:null,resolution:{response:{type:'allow_once'}},presentation:decisionPresentation({...projection({...policy,provenance}),resolution_provenance:provenance})} as unknown as Decision;
  const html=renderToStaticMarkup(<Review d={d} connected onError={()=>{}}/>);
  expect(html).not.toContain('<strong>Allowed once</strong>');expect(html).not.toContain('User response recorded.');
  if(provenance.kind==='reused_grant'){expect(html).toContain('original-decision');expect(html).toContain('No new user consent.');}
  const chat=renderToStaticMarkup(<Review d={d} connected conversation onError={()=>{}}/>);expect(chat).toContain('hidden=""');
 }
});

import {submitReviewResponse} from './review';
import {API} from './api';
// Protects the default production submission composition (storage + HTTP + decode),
// not only helpers: uncertain failure never changes UUID/scope or invents success.
test('production response path sends opaque IDs, retains errors and retries exactly',async()=>{
 const originalFetch=globalThis.fetch,storageDescriptor=Object.getOwnPropertyDescriptor(globalThis,'localStorage');
 const values=new Map<string,string>();
 Object.defineProperty(globalThis,'localStorage',{configurable:true,value:{getItem:(k:string)=>values.get(k)??null,setItem:(k:string,v:string)=>values.set(k,v)}});
 const d={id:'decision/path',session:'s',command:'c',attempt:'a',generation:'g',thread:'t',turn:'turn',item:'i',request:'r',revision:7,state:'pending',file:null,questions:[],resolution:null,dispatch_ms:null,delivered_ms:null,grant_consumed:false,detail:'',presentation:decisionPresentation(projection(policy))} as Decision;
 const sent:Record<string,unknown>[]=[];let mode='lost';
 try{
  globalThis.fetch=(async(path:unknown,init?:RequestInit)=>{
   if(String(path).endsWith('/responses/reconcile'))return new Response(JSON.stringify({message:'No authoritative rejection'}),{status:409});
   expect(['/api/decisions/decision%2Fpath/responses','/api/decisions/once/responses']).toContain(String(path));
   const body=JSON.parse(init?.body as string);sent.push(body);
   if(mode==='lost')throw Error('synthetic transport loss');
   if(mode==='stale')return new Response(JSON.stringify({message:'Stale scope option'}),{status:409});
   // Host Resolve intentionally does not echo scope_option_id; selection is policy metadata.
   const {scope_option_id,...resolution}=body;
   return new Response(JSON.stringify({...d,id:path==='/api/decisions/once/responses'?'once':d.id,state:'responded',revision:d.revision+1,resolution,presentation:projection({...policy,selected_option_id:scope_option_id})}));
  }) as typeof fetch;
  await expect(submitReviewResponse(d,{type:'allow_session'},'fixture',broader.id)).rejects.toThrow('Connection lost');
  expect(sent.length).toBe(1);expect(sent[0].scope_option_id).toBe(broader.id);
  expect(Object.keys(sent[0]).sort()).toEqual(['api','command_id','expected_revision','response','scope_option_id']);expect(sent[0].api).toBe(API);
  const first=JSON.stringify(sent[0]);
  // A changed selection while outcome is unknown is blocked before another effect.
  await expect(submitReviewResponse(d,{type:'allow_session'},'fixture',exact.id)).rejects.toThrow('identity is retained');expect(sent.length).toBe(1);
  mode='stale';await expect(submitReviewResponse(d,{type:'allow_session'},'fixture',broader.id)).rejects.toThrow('HTTP 409');
  mode='ok';
  await expect(submitReviewResponse(d,{type:'allow_session'},'fixture',broader.id)).resolves.toMatchObject({state:'responded',revision:8});
  expect(sent.map(v=>JSON.stringify(v))).toEqual([first,first,first]);
  expect([...values.values()]).toContain(first);
  await submitReviewResponse({...d,id:'once'}, {type:'allow_once'},'fixture',broader.id);
  expect(sent.at(-1)).not.toHaveProperty('scope_option_id');
 }finally{
  globalThis.fetch=originalFetch;
  if(storageDescriptor)Object.defineProperty(globalThis,'localStorage',storageDescriptor);else Reflect.deleteProperty(globalThis,'localStorage');
 }
});

test('default selection is the broadest offer when exact, command and family coexist',()=>{
 const relay={...exact,category:'relay'};
 const cmd={...relay,id:'cmd',kind:'bash_command',label:'This command, any timeout'};
 const fam={...relay,id:'fam',kind:'bash_prefix',label:'Same command family'};
 const p=permissionPolicy({...policy,options:[relay,cmd,fam]})!;
 expect(selectedScope(p,scopeBinding('b',1,p),null)?.id).toBe('fam');
 const any={...relay,id:'any',kind:'bash_any',label:'Any'};
 const workspace=permissionPolicy({...policy,options:[relay,cmd,fam,any]})!;
 const selected=selectedScope(workspace,scopeBinding('b',1,workspace),null);
 expect(consentRequest(API,'response',1,{type:'allow_session'},selected?.id).scope_option_id).toBe('any');
});

test('an MCP tool scope keeps its opaque selection and relay category',()=>{
 const relay={...exact,category:'relay'};
 const any={...relay,id:'mcp-tool-scope',kind:'mcp_tool_any',label:'Any for this tool'};
 const p=permissionPolicy({...policy,options:[relay,any]})!;
 const selected=selectedScope(p,scopeBinding('mcp',1,p),null);
 expect(consentRequest(API,'response',1,{type:'allow_session'},selected?.id).scope_option_id).toBe(any.id);
 expect(permissionPolicy({...p,options:[relay,{...any,category:'command'}]})).toBeUndefined();
});

// Protects opencode_shell explicit scope narrowing and binding isolation.
// Oracle: opencode-v2-parity contract. Fails if opencode_shell widens to relay/Any
// or carries a stale exact selection across decision ID or revision changes.
test('opencode_shell accepts exact and command_family with no widening or stale selection',()=>{
 const shellExact={...exact,id:'oc-exact',category:'opencode_shell',label:'This exact shell command',description:'Exact shell command in /project.'};
 const shellFamily={...shellExact,id:'oc-family',kind:'command_family',label:'Allow git.inspect',description:'Allow git.inspect from /project. Git status, diff, log, show, grep and branch listings can run configured helpers (diff.external, textconv, fsmonitor, pager).'};
 const offer={...policy,options:[shellExact,shellFamily]};
 const p=decisionPresentation(projection(offer))?.permission_policy!;
 expect(p.options.map(o=>o.id)).toEqual([shellExact.id,shellFamily.id]);
 const html=render(offer);
 expect(html.replace(/<[^>]+>/g,' ')).toContain(shellFamily.description);
 expect(html).toContain('value="oc-family" selected');
 expect(html).toContain('Allow git.inspect');
 const binding=scopeBinding('oc',1,p);
 expect(selectedScope(p,binding,null)?.id).toBe(shellFamily.id);
 const explicitExact={binding,id:shellExact.id};
 expect(selectedScope(p,binding,explicitExact)?.id).toBe(shellExact.id);
 expect(selectedScope(p,scopeBinding('oc-next',1,p),explicitExact)?.id).toBe(shellFamily.id);
 expect(selectedScope(p,scopeBinding('oc',2,p),explicitExact)?.id).toBe(shellFamily.id);
 for(const response of ['deny','allow_once','allow_session'] as const){
  expect(consentRequest(API,'response',1,{type:response},shellFamily.id).scope_option_id)
   .toBe(response==='allow_session'?shellFamily.id:undefined);
 }
 const exactOnly=permissionPolicy({...policy,options:[shellExact]})!;
 expect(selectedScope(exactOnly,scopeBinding('oc',1,exactOnly),null)?.id).toBe(shellExact.id);
 for(const invalid of [
  {...policy,options:[shellExact,{...shellFamily,category:'relay'}]},
  {...policy,options:[shellExact,{...shellFamily,category:'command'}]},
  {...policy,options:[shellExact,{...shellFamily,kind:'project_any',label:'Any'}]},
  {...policy,options:[shellExact,{...shellFamily,kind:'bash_any',label:'Any'}]},
  {...policy,options:[shellExact,{...shellFamily,kind:'bash_prefix',label:'Prefix'}]},
  {...policy,options:[shellExact,{...shellFamily,kind:'bash_command',label:'Command'}]},
 ]){
  expect(permissionPolicy(invalid)).toBeUndefined();
 }
});

test('intrinsic shell inspection and coordination retain distinct outcomes',()=>{
 const outcome=(kind:string)=>{
  const presentation=decisionPresentation({version:1,kind,validated:true,details:{command:'ls'},resolution_provenance:{kind:'intrinsic'}});
  const d={id:'intrinsic',revision:1,state:'delivered',questions:[],detail:'',presentation} as unknown as Decision;
  return renderToStaticMarkup(<Review d={d} connected onError={()=>{}}/>);
 };
 expect(outcome('bash')).toContain('Inspection allowed');
 expect(outcome('tool')).toContain('Coordination allowed');
});

// Protects OpenCode bash permission rendering of full projected command and cwd.
// Oracle: opencode-v2-parity bash view contract. Fails if command or cwd >4096
// chars are truncated, escaped control sequences are altered, or secrets leak.
test('OpenCode bash fixture renders full command and cwd with escaped controls and redaction',()=>{
 const shellExact={...exact,id:'oc-exact',category:'opencode_shell',label:'This exact shell command',description:'Exact shell command in /project.'};
 const shellFamily={...shellExact,id:'oc-family',kind:'command_family',label:'This shell command family',description:'Same shell command family in /project.'};
 const longCommand='printf a\\nb\\tc ' + 'x'.repeat(4200);
 const longCwd='/project/' + 'dir/'.repeat(1100);
 const bashProjection={
  version:1,
  kind:'bash',
  validated:true,
  details:{command:longCommand,cwd:longCwd,api_key:'should-not-render'},
  responses:['deny','allow_once','allow_session'],
  permission_policy:{...policy,options:[shellExact,shellFamily]},
 };
 const d={id:'oc-bash',revision:3,state:'pending',questions:[],detail:'',presentation:decisionPresentation(bashProjection)} as unknown as Decision;
 const html=renderToStaticMarkup(<Review d={d} connected onError={()=>{}}/>);
 expect(html).toContain(longCommand);
 expect(html).toContain(longCwd);
 expect(html).toContain('[redacted]');
 expect(html).not.toContain('should-not-render');
 const projected=decisionPresentation(bashProjection)!.permission_policy!;
 expect(projected.options.map(option=>option.id)).toEqual([shellExact.id,shellFamily.id]);
 expect(selectedScope(projected,scopeBinding(d.id,d.revision,projected),null)?.id).toBe(shellFamily.id);
});
