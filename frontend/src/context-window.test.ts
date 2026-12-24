import {test,expect} from 'bun:test';
import {renderToStaticMarkup} from 'react-dom/server';
import {turnUsageReading,cachePercent,ContextWindowIndicator,contextCompactLimit,contextReading,contextEstimate,leadContextReceipt} from './context-window';
const observation={basis:'codex-last-total',tokens:34794,capacity:258400,native_thread_id:'thread',native_turn_id:'turn',attempt:'attempt',model_id:'observed',observed_ms:100};
test('exact current attempt/thread/turn only, malformed and compacted observations are unavailable',()=>{
 const state={observation,compacted:false};
 const c=contextReading(state,'attempt','thread','turn');expect(contextEstimate(c)).toEqual({used:34794,max:258400,percent:9,modelMax:258400,autoCompact:null});
 for(const args of [['foreign','thread','turn'],['attempt','other','turn'],['attempt','thread','old']] as const)expect(contextReading(state,...args)).toBeUndefined();
 for(const patch of [{tokens:-1},{tokens:1.5},{tokens:Number.MAX_SAFE_INTEGER+1},{capacity:0},{observed_ms:Infinity},{basis:'cumulative-session'},{model_id:{raw:'private'}}])expect(contextReading({observation:{...observation,...patch}},'attempt','thread','turn')).toBeUndefined();
 expect(contextReading({...state,compacted:true},'attempt','thread','turn')).toBeUndefined();
 expect(contextEstimate()).toEqual({used:null,max:null,percent:null,modelMax:null,autoCompact:null});
 expect(contextEstimate({...observation,tokens:null} as any).percent).toBeNull();
 expect(contextEstimate({...observation,capacity:12000} as any).percent).toBe(100);
});

// ASSIGN81-Q02: current ownership selects the indicator; old observations remain
// available in immutable receipt history. Oracle: generation/context contract.
test('Lead context follows generation and native ownership, preserving historical readings',()=>{
 const session:any={id:'s',contract:{generation:2,leadTask:'lead'},native:null};
 const old:any={id:'old',session:'s',phase:'completed',mode:'session_v1',attempt:'attempt',thread:'thread',turn:'turn',context:{observation},configuration:{session_contract:{generation:1,leadTask:'lead'}}};
 const receipts=[old],history=JSON.stringify(receipts);
 expect(leadContextReceipt(session,receipts)).toBeUndefined();
 session.native={thread:'thread',mode:'session_v1'};
 expect(leadContextReceipt(session,receipts)).toBeUndefined();
 const current:any={...old,id:'new',attempt:'new-attempt',thread:'new-thread',context:{observation:{...observation,attempt:'new-attempt',native_thread_id:'new-thread'}},configuration:{session_contract:{generation:2,leadTask:'lead'}}};
 session.native.thread='new-thread';
 expect(leadContextReceipt(session,[old,current])).toBe(current);
 expect(contextReading(current.context,current.attempt,current.thread,current.turn)).toEqual(current.context.observation);
 expect(leadContextReceipt(session,[old,{...current,phase:'queued'}])).toBeUndefined();
 expect(leadContextReceipt(session,[old,{...current,session:'foreign'}])).toBeUndefined();
 expect(leadContextReceipt(session,[old,{...current,configuration:{session_contract:{generation:2,leadTask:'foreign'}}}])).toBeUndefined();
 // Member-only and no-op changes keep generation/context, including on restart.
 expect(leadContextReceipt(JSON.parse(JSON.stringify({...session,contract:{...session.contract,revision:9}})),[old,current])).toBe(current);
 expect(leadContextReceipt({...session,native:null},[old,current])).toBeUndefined();
 const legacy:any={id:'s',native:{thread:'thread',mode:'read_only'}};
 expect(leadContextReceipt(legacy,[{...old,mode:'read_only',configuration:null}])).toBeDefined();
 expect(leadContextReceipt({...legacy,native:{...legacy.native,thread:'released'}},[old])).toBeUndefined();
 expect(JSON.stringify(receipts)).toBe(history);
});

// Claude context is the CLI's own current-request occupancy; percent is the plain ratio.
test('Claude basis is accepted per exact owner, with a plain-ratio percentage',()=>{
 const claude={...observation,basis:'claude-context-usage',tokens:50000,capacity:200000};
 const c=contextReading({observation:claude},'attempt','thread','turn');
 expect(contextEstimate(c)).toEqual({used:50000,max:200000,percent:25,modelMax:200000,autoCompact:null});
 expect(contextEstimate({...claude,tokens:300000} as any).percent).toBe(100);
 expect(contextReading({observation:claude},'attempt','thread','other')).toBeUndefined();
 expect(contextReading({observation:claude,compacted:true},'attempt','thread','turn')).toBeUndefined();
});

test('valid tokens with an absent capacity stay tokens-only, never a guessed percentage',()=>{
 const c=contextReading({observation:{...observation,basis:'claude-context-usage',tokens:42000,capacity:null}},'attempt','thread','turn');
 expect(contextEstimate(c)).toEqual({used:42000,max:null,percent:null,modelMax:null,autoCompact:null});
});

test('Antigravity displays ACP occupancy against the reported window',()=>{
 const c=contextReading({observation:{...observation,basis:'agy-acp-usage',tokens:42000,capacity:105000}},'attempt','thread','turn');
 expect(contextEstimate(c)).toEqual({used:42000,max:105000,percent:40,modelMax:105000,autoCompact:null});
 expect(contextReading({observation:null},'attempt','thread','turn')).toBeUndefined();
});

test('Antigravity uses the observed compaction limit while retaining the model window',()=>{
 const read=(patch:Record<string,unknown>={})=>contextReading({observation:{...observation,basis:'agy-acp-usage',tokens:250000,capacity:1048576,...patch}},'attempt','thread','turn');
 const active=read({compact_window:500000});
 expect(contextEstimate(active,400000)).toEqual({used:250000,max:500000,percent:50,modelMax:1048576,autoCompact:500000});
 expect(contextEstimate(read())).toEqual({used:250000,max:1048576,percent:24,modelMax:1048576,autoCompact:null});
 const settings={window:500000,agy:true,claude:false,codex:false};
 expect(contextEstimate(read(),contextCompactLimit(read(),settings)).percent).toBe(50);
 expect(contextCompactLimit(read(),{...settings,windows:{agy:250000,claude:500000,codex:500000}})).toBe(250000);
 expect(contextCompactLimit(contextReading({observation},'attempt','thread','turn'),settings)).toBeUndefined();
 expect(contextEstimate(read({compact_window:null}),500000).percent).toBe(50);
 expect(contextEstimate(read({capacity:null,compact_window:500000})).percent).toBe(50);
 for(const invalid of [0,-1,1.5,Number.MAX_SAFE_INTEGER+1,'500000'])expect(read({compact_window:invalid})).toBeUndefined();
 expect(contextEstimate(read({capacity:200000,compact_window:500000}))).toEqual({used:250000,max:200000,percent:100,modelMax:200000,autoCompact:null});
});

test('indicator uses the effective limit for the pill and shows both capacities in its details',()=>{
 const read=(capacity:number,compact_window?:number)=>contextReading({observation:{...observation,basis:'agy-acp-usage',tokens:250000,capacity,compact_window}},'attempt','thread','turn');
 const active=ContextWindowIndicator({observation:read(1048576,500000)});
 expect(renderToStaticMarkup(active)).toContain('≈50% · 250k / 500k');
 const details=renderToStaticMarkup(active.props.children);
 expect(details).toMatch(/Auto-compact<\/dt><dd>500,000 tokens/);
 expect(details).toMatch(/Model window<\/dt><dd>1,048,576 tokens/);
 expect(details).toContain('/ 500,000 tokens');
 const inactive=ContextWindowIndicator({observation:read(1048576)});
 expect(renderToStaticMarkup(inactive)).toContain('≈24% · 250k / 1.05m');
 for(const indicator of [inactive,ContextWindowIndicator({observation:read(200000,500000)})]){
  expect(renderToStaticMarkup(indicator.props.children)).not.toContain('<dt>Auto-compact</dt>');
 }
});

const readUsage=(patch:Record<string,unknown>={})=>turnUsageReading({turn_usage:{
 native_thread_id:'t',native_turn_id:'u',attempt:'a',observed_ms:1,basis:'codex-last',
 input_tokens:100,cached_read_tokens:90,...patch,
}},'a','t','u');
test('cache ratios use the runner prompt total, never output or window usage',()=>{
 expect(cachePercent(readUsage())).toBe(90);
 expect(cachePercent(readUsage({cached_read_tokens:60,cached_write_tokens:30}))).toBe(60);
 for(const basis of ['agy-turn','claude-result']){
  expect(cachePercent(readUsage({basis,input_tokens:5,cached_write_tokens:5,output_tokens:90}))).toBe(90);
  expect(cachePercent(readUsage({basis,input_tokens:5}))).toBeUndefined();
 }
 for(const patch of [{input_tokens:0,cached_read_tokens:0},{cached_read_tokens:101},{cached_read_tokens:60,cached_write_tokens:41},{input_tokens:null},{cached_read_tokens:null}])
  expect(cachePercent(readUsage(patch))).toBeUndefined();
});
test('usage rejects foreign identities, malformed counters and compacted turns',()=>{
 for(const patch of [{basis:'unknown'},{attempt:'other'},{native_thread_id:'x'},{native_turn_id:'y'},{model_id:'bad\n'},{observed_ms:9e15},{thought_tokens:-1},{output_tokens:1.5},{total_tokens:2**53}])
  expect(readUsage(patch)).toBeUndefined();
 expect(turnUsageReading({turn_usage:readUsage(),compacted:true},'a','t','u')).toBeUndefined();
});
test('cache summary is accessible, warns on low hits and omits unknown rows',()=>{
 const c=contextReading({observation},'attempt','thread','turn');
 const pill=(cached_read_tokens?:number)=>ContextWindowIndicator({observation:c,turnUsage:readUsage({cached_read_tokens,output_tokens:0})});
 const low=pill(0);
 expect(renderToStaticMarkup(low)).toContain('aria-label="Agent context details: ≈9% · 34.8k / 258k · 0% cache"');
 expect(renderToStaticMarkup(low)).toContain('cache--warning');
 expect(renderToStaticMarkup(pill(99))).not.toContain('cache--warning');
 expect(renderToStaticMarkup(pill())).not.toContain('cache');
 const details=renderToStaticMarkup(pill(99).props.children);
 expect(details).toContain('99% cached');
 expect(details).toContain('Uncached input</dt><dd>1<');
 expect(details).toContain('Output</dt><dd>0<');
 expect(details).not.toContain('Cache write');
 const written=renderToStaticMarkup(ContextWindowIndicator({observation:c,turnUsage:readUsage({cached_read_tokens:60,cached_write_tokens:30})}).props.children);
 expect(written).toContain('60% cached');
 expect(written).toContain('Cache read</dt><dd>60<');
 expect(written).toContain('Cache write</dt><dd>30<');
 expect(written).toContain('Uncached input</dt><dd>10<');
});
