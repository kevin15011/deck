import {expect,test} from 'bun:test';
import {saveAndRead,viewerLogin} from './forge-state';

test('stale edits and lost replies refresh before another action without repeating the write',async()=>{
 for(const status of ['stale','lost']){
  const calls:string[]=[];
  const result=await saveAndRead(async body=>{
   calls.push(body?'write':'read');
   if(!body)return {status:'ok',data:{enabled:false,revision:9}};
   if(status==='lost')throw Error();
   return {status};
  },{action:'enable'});
  expect(calls).toEqual(['write','read']);
  expect(result.data).toEqual({enabled:false,revision:9});
  expect(result.error).toBe(status==='lost'?'unknown':status);
 }
});
test('an unavailable refresh leaves no editable snapshot',async()=>{
 const result=await saveAndRead(async body=>body?{status:'timeout'}:{status:'busy'},{action:'disable'});
 expect(result.data).toBeUndefined();
});
test('GitHub identity comes from a single verified login',()=>{
 expect(viewerLogin('viewer')).toBe('viewer');
 for(const value of [undefined,[],['old'],'',' ','a'.repeat(129)])expect(viewerLogin(value)).toBeUndefined();
});
