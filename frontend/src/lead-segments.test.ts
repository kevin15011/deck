import {test,expect} from 'bun:test';
import {partitionLeadSegments,isLeadUpdateReplacement,leadMessageTimes} from './lead-segments';
// Protects completed OpenCode history when the old adapter stored progress only.
test('recovers the last OpenCode reply without changing pending or interrupted updates',()=>{
 const single=[{start:0,at_ms:1,kind:'progress' as const}];
 const times=[...single,{start:5,at_ms:2,kind:'progress' as const}];
 const restored=(text:string,raw:typeof times)=>partitionLeadSegments(text,leadMessageTimes(raw,'opencode','completed'));
 expect(restored('Ready',single)?.answers.map(a=>a.text)).toEqual(['Ready']);
 expect(restored('🔎…Ready',times)?.answers.map(a=>a.text)).toEqual(['Ready']);
 expect(restored('🔎…Ready',times)?.progress.map(a=>a.text)).toEqual(['🔎…']);
 expect(leadMessageTimes(times,'opencode','running')).toEqual(times);
 expect(leadMessageTimes(times,'opencode','failed')).toEqual(times);
 expect(leadMessageTimes(times,'claude','completed')).toEqual(times);
 expect(times[1].kind).toBe('progress');
});
test('partitions progress and answers while preserving legacy receipts',()=>{
 const times=[{start:0,at_ms:1,kind:'progress' as const},{start:5,at_ms:2,kind:'answer' as const}];
 expect(partitionLeadSegments('one\n\ntwo',times)).toEqual({progress:[{start:0,at_ms:1,kind:'progress',text:'one'}],answers:[{start:5,at_ms:2,kind:'answer',text:'two'}]});
 expect(partitionLeadSegments('old',[{start:0,at_ms:1}])).toBeNull();
});
test('only a different live segment replaces an update',()=>{
 expect(isLeadUpdateReplacement(0,0,true)).toBe(false);
 expect(isLeadUpdateReplacement(0,5,true)).toBe(true);
 expect(isLeadUpdateReplacement(0,5,false)).toBe(false);
});
