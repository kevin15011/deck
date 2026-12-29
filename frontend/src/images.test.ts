import {test,expect} from 'bun:test';
import {readFileSync} from 'node:fs';
import {imageLimitProblem,imageProblem} from './images';
// Execute the actual hook with only React scheduling and browser transport/storage faked.
// Oracle Q01: removal remains durable until acknowledgment, never becomes submit input.
function fixture(saved=new Map<string,string>(),fetchUpload:typeof fetch=fetch){
 const effects:(()=>void|(()=>void))[]=[],errors:string[]=[],calls:{method:string;url:string}[]=[];
 let fail=true;
 const source=readFileSync(new URL('./images.tsx',import.meta.url),'utf8').replace(/^import .*\n/gm,'').replace(/^export /gm,'');
 const js=new Bun.Transpiler({loader:'tsx'}).transformSync(source);
 const hook=new Function('useRef','useState','useEffect','useLayoutEffect','load','save','request','imageAttachment','gsap','fetch',js+';return useImages;')(
  (current:unknown)=>({current}),(v:unknown)=>[v,()=>{}],(f:()=>void)=>effects.push(f),()=>{},
  (k:string)=>saved.get(k)||'',(k:string,v:string)=>saved.set(k,v),async(method:string,url:string)=>{calls.push({method,url});if(fail)throw Error('offline');return {};},(v:unknown)=>v,{},fetchUpload
 );
 const originalWindow=globalThis.window;globalThis.window={addEventListener(){},removeEventListener(){},setInterval(){return 0;},clearInterval(){}} as unknown as Window & typeof globalThis;
 const images=hook((s:string)=>errors.push(s));effects.forEach(f=>f());globalThis.window=originalWindow;
 return {images,saved,errors,calls,reconnect:()=>{fail=false;images.restore('scope','source-session');}};
}
test('lost removal acknowledgment survives reload and retries the source session',async()=>{
 const saved=new Map([['scope.images',JSON.stringify([{id:'upload-one',name:'one',size:1,status:'error'},{id:'upload-sibling',name:'sibling',size:1,status:'error'}])]]);
 const a=fixture(saved);a.images.restore('scope','source-session');a.images.remove('scope','source-session','upload-one');await Bun.sleep(0);
 expect(JSON.parse(saved.get('scope.images')!).some((v:any)=>v.id==='upload-one')).toBe(true);
 expect(a.errors.some(v=>/remov|cleanup/i.test(v))).toBe(true);
 const b=fixture(saved);b.images.restore('scope','source-session');await Bun.sleep(0);b.reconnect();await Bun.sleep(0);
 expect(b.calls.some(v=>v.method==='DELETE'&&v.url.includes('/source-session/uploads/upload-one'))).toBe(true);
 expect(JSON.parse(saved.get('scope.images')!).map((v:any)=>v.id)).toEqual(['upload-sibling']);
});

test('late upload completion retries removal and never revives the removed input',async()=>{
 let finish!:(v:Response)=>void;
 const transport=(()=>new Promise<Response>(resolve=>finish=resolve)) as unknown as typeof fetch;
 const a=fixture(new Map(),transport);
 a.images.add('scope','source-session',[new File(['image'],'one.png',{type:'image/png'})]);
 const id=JSON.parse(a.saved.get('scope.images')!)[0].id;
 a.images.remove('scope','source-session',id);await Bun.sleep(0);
 finish(new Response(JSON.stringify({id:'server-image'})));await Bun.sleep(0);
 expect(JSON.parse(a.saved.get('scope.images')!)[0].removing).toBe('source-session');
 expect(a.calls.filter(v=>v.method==='DELETE').length).toBeGreaterThanOrEqual(2);
 a.reconnect();await Bun.sleep(0);
 expect(JSON.parse(a.saved.get('scope.images')!)).toEqual([]);
});

test('only accepted files receive positions, pending removals are excluded, recall deduplicates',()=>{
 const a=fixture(new Map(), (()=>new Promise(()=>{})) as unknown as typeof fetch);
 const file=(type:string)=>new File(['x'],'image',{type});
 const files=[file('image/gif'),file('image/png'),file('image/jpeg')];
 expect(a.images.add('scope','session',files)).toEqual([1,2]);
 const first=a.images.visible('scope')[0];
 a.images.remove('scope','session',first.id);
 expect(a.images.add('scope','session',Array.from({length:8},()=>file('image/png')))).toEqual([2,3,4,5,6,7,8]);
 expect(a.images.add('scope','session',[file('image/png')])).toEqual([]);
 const image={id:'server',size:1};
 a.images.recall('other',[image,image]);
 a.images.recall('other',[image]);
 expect(a.images.visible('other')).toHaveLength(1);
});

test('a rejected image names the file, the limit it missed and what to use',()=>{
 const mb=1024*1024,file=(name:string,type:string,size=1)=>({name,type,size});
 expect(imageProblem(file('shot.tiff','image/tiff'),0,0)).toBeUndefined();
 expect(imageProblem(file('shot.TIF',''),0,0)).toBeUndefined();
 expect(imageProblem(file('shot.tiff',''),0,0)).toBeUndefined();
 expect(imageProblem(file('shot.heic','image/heic'),0,0)).toBe('"shot.heic" was not attached: HEIC is not supported. Use PNG, JPEG, WebP or TIFF.');
 expect(imageProblem(file('photo.heic',''),0,0)).toContain('HEIC is not supported');
 expect(imageProblem(file('big.png','image/png',5*mb+1),0,0)).toContain('it is 5.1 MiB and the limit is 5 MiB per image');
 expect(imageProblem(file('ninth.png','image/png'),8,0)).toContain('up to 8 images');
 expect(imageProblem(file('last.png','image/png',4*mb),5,17*mb)).toContain('would total 21 MiB and the limit is 20 MiB');
 expect(imageProblem(file('late.tiff','image/tiff',4*mb),5,25*mb)).toContain('would total 25 MiB');
 expect(imageProblem(file('empty.png','image/png',0),0,0)).toContain('the file is empty');
 expect(imageProblem(file('edge.png','image/png',5*mb),7,15*mb)).toBeUndefined();
 expect(imageProblem(file('shot.PNG',''),0,0)).toBeUndefined();
});

test('supported images are accepted under alternate or generic types',()=>{
 const problem=(name:string,type:string)=>imageProblem({name,type,size:1},0,0);
 for(const type of ['image/x-tiff','image/tif'])expect(problem('scan',type)).toBeUndefined();
 for(const name of ['scan.tif','scan.TIFF','shot.png','photo.jpg','photo.jpeg','art.webp'])expect(problem(name,'application/octet-stream')).toBeUndefined();
 expect(problem('photo.heic','application/octet-stream')).toContain('HEIC is not supported');
 expect(problem('notes.tiff','text/plain')).toBeDefined();
});

test('rejected files share one message and accepted files still attach',()=>{
 const a=fixture(new Map(), (()=>new Promise(()=>{})) as unknown as typeof fetch);
 expect(a.images.add('scope','session',[new File(['x'],'a.heic',{type:'image/heic'}),new File(['x'],'b.png',{type:'image/png'}),new File(['x'],'c.gif',{type:'image/gif'})])).toEqual([1]);
 expect(a.errors).toEqual(['"a.heic" was not attached: HEIC is not supported. Use PNG, JPEG, WebP or TIFF. "c.gif" was not attached: GIF is not supported. Use PNG, JPEG, WebP or TIFF. Your text is retained.']);
});

test('TIFF previews wait for the stored PNG and count its size on subsequent additions',async()=>{
 const mb=1024*1024;
 const a=fixture(new Map(),(async()=>Response.json({id:crypto.randomUUID(),size:5*mb,mime:'image/png'})) as unknown as typeof fetch);
 const files=Array.from({length:4},()=>new File(['x'],'shot.tif',{type:'image/tiff'}));
 expect(a.images.add('scope','session',files)).toEqual([1,2,3,4]);
 expect(a.images.visible('scope')[0].src).toBeUndefined();
 await Bun.sleep(0);
 expect(a.images.visible('scope')[0].attachment.mime).toBe('image/png');
 expect(a.images.add('scope','session',[new File(['x'],'shot.png',{type:'image/png'})])).toEqual([]);
 expect(a.errors[0]).toContain('20 MiB');
});

test('a TIFF counts toward the message limit by its stored PNG size, not its source size',async()=>{
 const mb=1024*1024,stored=[mb,4*mb];
 const a=fixture(new Map(),(async()=>Response.json({id:crypto.randomUUID(),size:stored.shift(),mime:'image/png'})) as unknown as typeof fetch);
 const tiff=()=>new File([new Uint8Array(4*mb)],'shot.tiff',{type:'image/tiff'});
 a.images.recall('scope',[5,5,5,2].map((size,i)=>({id:'image-'+i,size:size*mb})));
 expect(a.images.add('scope','session',[tiff()])).toEqual([5]);
 expect(imageProblem({name:'next.png',type:'image/png',size:4*mb},5,17*mb)).toContain('20 MiB');
 await Bun.sleep(0);
 expect(imageLimitProblem(a.images.visible('scope'))).toBeUndefined();
 expect(a.images.add('scope','session',[tiff()])).toEqual([6]);
 await Bun.sleep(0);
 expect(imageLimitProblem(a.images.visible('scope'))).toContain('20 MiB');
 expect(a.errors).toEqual([]);
});

test('recalled images beyond a message limit stay in the draft and block sending until removed',()=>{
 const mb=1024*1024,recalled=(count:number,size:number)=>{
  const a=fixture();
  a.images.recall('scope',Array.from({length:count},(_,i)=>({id:'image-'+i,size})));
  return a.images.visible('scope');
 };
 const nine=recalled(9,1);
 expect(nine).toHaveLength(9);
 expect(imageLimitProblem(nine)).toContain('up to 8 images and this one has 9. Remove 1');
 expect(imageLimitProblem(nine.slice(1))).toBeUndefined();
 expect(imageLimitProblem(recalled(4,5*mb))).toBeUndefined();
 expect(imageLimitProblem(recalled(5,5*mb))).toContain('20 MiB');
});
