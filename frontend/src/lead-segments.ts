import type {Receipt} from './api';
type Time=NonNullable<Receipt['message_times']>[number];
export function leadMessageTimes(times:Receipt['message_times'],runner:string|null|undefined,phase:Receipt['phase']):Receipt['message_times'] {
 if(runner!=='opencode'||phase!=='completed'||!times?.length||!times.every(t=>t.kind==='progress'))return times;
 // Older OpenCode receipts kept the streamed offsets but dropped the two
 // newline separators between segments when saving the concatenated report.
 return times.map((t,i)=>({...t,start:Math.max(0,t.start-2*i),kind:i===times.length-1?'answer':'progress'}));
}
export function isLeadUpdateReplacement(previous:number,next:number,running:boolean){return running&&previous!==next;}
export function partitionLeadSegments(text:string,times?:Receipt['message_times']) {
 if(!times?.length||times.some(t=>!t.kind))return null;
 const progress:(Time&{text:string})[]=[],answers:(Time&{text:string})[]=[];
 times.forEach((t,i)=>{let part=text.slice(t.start,times[i+1]?.start);if(i+1<times.length&&part.endsWith('\n\n'))part=part.slice(0,-2);(t.kind==='progress'?progress:answers).push({...t,text:part});});
 return {progress,answers};
}
