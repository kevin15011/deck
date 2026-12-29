import {test,expect} from 'bun:test';
import {readFileSync} from 'node:fs';
import ts from 'typescript';
import {pendingCommands,retainCommand,forgetCommand,matchesCommand,type PendingCommand} from './command-pending';
import {admitCommand,acknowledgedDraft} from './command-admission';
import {readDraft,writeDraft} from './draft-storage';
import {restoreInput} from './input-recall';
import type {Receipt,ImageAttachment} from './api';

function storage(){const values=new Map<string,string>();return {get length(){return values.size;},key:(i:number)=>[...values.keys()][i]??null,getItem:(k:string)=>values.get(k)??null,setItem:(k:string,v:string)=>{values.set(k,v);},removeItem:(k:string)=>{values.delete(k);},clear:()=>values.clear()} as Storage;}
// Exercise the actual App callback without mounting a browser. Only browser
// state/storage and image-hook effects are supplied by this harness.
function fixture(){
 const localStorage=storage(),scope={current:'owner'},draftRef={current:'Next message'},selectionRef={current:undefined},submissionSelection={current:undefined};
 const volatileDrafts={current:new Map<string,{text:string;baseline:string}>()};
 const load=(k:string)=>readDraft(localStorage,'deck2.'+k),save=(k:string,v:string)=>writeDraft(localStorage,'deck2.'+k,v);
 const imagesByOwner=new Map<string,ImageAttachment[]>();
 const images={consume:(owner:string,ids:string[])=>{imagesByOwner.set(owner,(imagesByOwner.get(owner)||[]).filter(a=>!ids.includes(a.id)));return ids.map(()=>0);}};
 const setDraft=(v:string)=>{draftRef.current=v;};
 const clearPending=(p:PendingCommand,owner=scope.current)=>forgetCommand(localStorage,owner,p);
 let cleared=0;const onDraftCleared=()=>{cleared++;};
 const source=readFileSync(new URL('./app-composer-state.ts',import.meta.url),'utf8');
 const module=ts.createSourceFile('app-composer-state.ts',source,ts.ScriptTarget.Latest,true);
 const factory=module.statements.find(node=>ts.isFunctionDeclaration(node)&&node.name?.text==='pendingInputCallbacks');
 const callback=factory&&ts.isFunctionDeclaration(factory)&&factory.body?.statements.find(node=>ts.isFunctionDeclaration(node)&&node.name?.text==='acknowledge');
 if(!callback)throw Error('The production acknowledgment callback could not be found.');
 const js=new Bun.Transpiler({loader:'ts'}).transformSync(callback.getText(module)+'\nreturn acknowledge;');
 const acknowledge=new Function('localStorage','scope','draftRef','selectionRef','submissionSelection','load','save','images','setDraft','clearPending','selectDecision','matchesCommand','pendingCommands','acknowledgedDraft','volatileDrafts','onDraftCleared',js)(localStorage,scope,draftRef,selectionRef,submissionSelection,load,save,images,setDraft,clearPending,()=>{},matchesCommand,pendingCommands,acknowledgedDraft,volatileDrafts,onDraftCleared) as (p:PendingCommand,r:Receipt,owner?:string)=>void;
 const p:PendingCommand={id:'input',session:'session',prompt:'Next message',mode:'session_v1',fresh:false,attachments:['image'],queue:true,target:null};
 const attachment={id:'image',size:12,mime:'image/png'} as unknown as ImageAttachment;
 const r={...p,attachments:[attachment],phase:'queued',dispatch_ms:null,attempt:'attempt'} as unknown as Receipt;
 save('owner.draft',p.prompt);imagesByOwner.set('owner',[attachment]);retainCommand(localStorage,'owner',p);
 return {localStorage,scope,draftRef,load,save,volatileDrafts,imagesByOwner,acknowledge,p,r,cleared:()=>cleared};
}
// Protects Q99-01. Oracle: confirmed recall transfers ownership back to the
// editable draft; a late/repeated POST acknowledgment cannot consume it again.
test('poll acknowledgment then confirmed recall survives delayed and repeated POST acknowledgments',async()=>{
 const f=fixture();f.acknowledge(f.p,f.r);
 expect(f.load('owner.draft')).toBe('');expect(f.imagesByOwner.get('owner')).toEqual([]);
 expect(f.cleared()).toBe(1);
 await restoreInput(f.localStorage,'owner',f.r,async()=>({id:f.r.id,session:f.r.session,attempt:f.r.attempt,state:'cancelled'}),text=>{f.draftRef.current=text;},r=>{f.imagesByOwner.set('owner',r.attachments);});
 expect(f.load('owner.draft')).toBe(f.p.prompt);expect(f.imagesByOwner.get('owner')).toEqual(f.r.attachments);
 f.acknowledge(f.p,f.r);f.acknowledge(f.p,f.r);
 expect(f.cleared()).toBe(1);
 expect(f.load('owner.draft')).toBe(f.p.prompt);expect(f.draftRef.current).toBe(f.p.prompt);expect(f.imagesByOwner.get('owner')).toEqual(f.r.attachments);
 // Same text/images now belong to a later submission, not the original ID.
 const later={...f.p,id:'later'};retainCommand(f.localStorage,'owner',later);
 f.scope.current='other';f.draftRef.current='Other session';f.save('other.draft','Other session');f.imagesByOwner.set('other',f.r.attachments);
 f.acknowledge(f.p,f.r,'owner');
 expect(f.cleared()).toBe(1);
 expect(f.load('owner.draft')).toBe(f.p.prompt);expect(f.imagesByOwner.get('owner')).toEqual(f.r.attachments);
 expect(pendingCommands(f.localStorage,'owner','session')).toEqual([later]);
 expect(f.load('other.draft')).toBe('Other session');expect(f.draftRef.current).toBe('Other session');expect(f.imagesByOwner.get('other')).toEqual(f.r.attachments);
});
// Protects first acknowledgment ownership across navigation and receipt mismatch.
// Oracle: only the matching retained submission may clean its owning scope.
test('first acknowledgment after session switch cleans only its retained owner',()=>{
 const f=fixture();f.scope.current='other';f.draftRef.current=f.p.prompt;f.save('other.draft',f.p.prompt);f.imagesByOwner.set('other',f.r.attachments);
 expect(()=>f.acknowledge(f.p,{...f.r,id:'foreign'},'owner')).toThrow();
 expect(f.load('owner.draft')).toBe(f.p.prompt);
 f.acknowledge(f.p,f.r,'owner');expect(f.load('owner.draft')).toBe('');expect(f.imagesByOwner.get('owner')).toEqual([]);
 expect(f.cleared()).toBe(0);
 expect(f.load('other.draft')).toBe(f.p.prompt);expect(f.draftRef.current).toBe(f.p.prompt);expect(f.imagesByOwner.get('other')).toEqual(f.r.attachments);
});

test('a terminal draft acknowledgment preserves an edit from another browser tab',()=>{
 const f=fixture();
 f.volatileDrafts.current.set('owner',{text:f.p.prompt,baseline:'Typed first'});
 f.save('owner.draft','Edit from another tab');
 f.acknowledge(f.p,f.r);
 // This tab's volatile composer draft was cleared, while the other tab's stored draft remained intact.
 expect(f.cleared()).toBe(1);
 expect(f.volatileDrafts.current.has('owner')).toBe(false);
 expect(f.draftRef.current).toBe('');
 expect(f.load('owner.draft')).toBe('Edit from another tab');

 const diverged=fixture();
 diverged.save('owner.draft','Edit from another tab');
 diverged.acknowledge(diverged.p,diverged.r);
 expect(diverged.cleared()).toBe(0);
 expect(diverged.draftRef.current).toBe(diverged.p.prompt);
 expect(diverged.load('owner.draft')).toBe('Edit from another tab');
});

test('only a matching acknowledgment removes the submitted prefix after continued typing', async()=>{
 const f=fixture();
 const typed=f.p.prompt+'\n  Follow-up';
 f.draftRef.current=typed;f.save('owner.draft',typed);
 await expect(admitCommand(f.localStorage,'owner',f.p,async()=>{throw Error('connection lost');})).rejects.toThrow('connection lost');
 expect(f.draftRef.current).toBe(typed);
 expect(f.load('owner.draft')).toBe(typed);
 expect(pendingCommands(f.localStorage,'owner','session')).toEqual([f.p]);
 f.acknowledge(f.p,f.r);
 expect(f.cleared()).toBe(0);
 expect(f.draftRef.current).toBe('  Follow-up');
 expect(f.load('owner.draft')).toBe('  Follow-up');
});

test('image-only acknowledgment signals cleared only when no new draft was typed',()=>{
 const empty=fixture();
 const imageOnly={...empty.p,id:'image-only',prompt:''};
 const imageReceipt={...empty.r,id:'image-only',prompt:''};
 forgetCommand(empty.localStorage,'owner',empty.p);
 retainCommand(empty.localStorage,'owner',imageOnly);
 empty.draftRef.current='';empty.save('owner.draft','');
 empty.acknowledge(imageOnly,imageReceipt);
 expect(empty.cleared()).toBe(1);

 const typed=fixture();
 forgetCommand(typed.localStorage,'owner',typed.p);
 retainCommand(typed.localStorage,'owner',imageOnly);
 typed.draftRef.current='New note';typed.save('owner.draft','New note');
 typed.acknowledge(imageOnly,imageReceipt);
 expect(typed.cleared()).toBe(0);
 expect(typed.draftRef.current).toBe('New note');
});
