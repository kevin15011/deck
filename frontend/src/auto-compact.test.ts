import {test,expect} from 'bun:test';
import {API} from './api';
import {parseAutoCompact} from './auto-compact';

// Protects: the settings view only renders host responses with the current API
// and a complete per-runner intent. Fails if malformed payloads are accepted.
test('automatic compaction settings accept only complete current responses',()=>{
 const ok={api:API,window:500000,claude:true,codex:false,agy:true};
 expect(parseAutoCompact(ok)).toEqual({window:500000,claude:true,codex:false,agy:true});
 for(const bad of [null,{...ok,api:API-1},{...ok,window:0},{...ok,window:'500000'},{...ok,claude:'yes'},{api:API,window:500000,claude:true,codex:false}])
  expect(()=>parseAutoCompact(bad)).toThrow();
});

test('compaction windows are complete and limited to supported token counts',()=>{
 const windows={agy:250000,codex:500000,claude:250000} as const;
 const ok={api:API,window:500000,claude:true,codex:false,agy:true,windows};
 expect(parseAutoCompact(ok).windows).toEqual(windows);
 for(const invalid of [null,{}, {...windows,agy:160000},{...windows,codex:'250000'},{...windows,claude:false}])
  expect(()=>parseAutoCompact({...ok,windows:invalid})).toThrow();
});
