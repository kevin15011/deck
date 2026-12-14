import {recordingWav} from './audio-pcm';

export type Capture={limitSeconds:number;recent(signal:AbortSignal):Promise<Uint8Array|undefined>;stop():Promise<Uint8Array>;cancel():void};
export const captureAvailable=()=>window.isSecureContext&&!!navigator.mediaDevices?.getUserMedia&&typeof AudioWorkletNode!=='undefined';
/** The permission promise may outlive cancellation. Always stop a late stream. */
export async function startCapture(signal:AbortSignal,onLimit:()=>void,onLevel?:(level:number,seconds:number)=>void,onInterrupted?:()=>void):Promise<Capture>{
 const stream=await navigator.mediaDevices.getUserMedia({audio:{channelCount:1,echoCancellation:true,noiseSuppression:true,autoGainControl:true}});
 if(signal.aborted){stream.getTracks().forEach(t=>t.stop());throw Error('Dictation cancelled');}
 let context:AudioContext;try{context=new AudioContext();}catch(error){stream.getTracks().forEach(t=>t.stop());throw error;}
 const chunks:Float32Array[]=[];
 const rate=context.sampleRate;
 let count=0,closed=false,node:AudioWorkletNode|undefined,flushed:(()=>void)|undefined;

 const close=()=>{if(closed)return;closed=true;stream.getTracks().forEach(t=>t.stop());node?.disconnect();void context.close();};
 const clearAudio=()=>{chunks.length=0;count=0;};
 const cancel=()=>{close();clearAudio();flushed?.();};
 signal.addEventListener('abort',cancel,{once:true});
 try{
  if(!Number.isFinite(rate)||rate<8000||rate>192000)throw Error('Unsupported microphone sample rate');
  await context.audioWorklet.addModule('/dictation-worklet.js');if(signal.aborted)throw Error('Dictation cancelled');
  node=new AudioWorkletNode(context,'deck-dictation-capture');
  const source=context.createMediaStreamSource(stream);source.connect(node);node.connect(context.destination);
  const max=Math.min(rate*300,16000000);
  const limit=()=>{close();flushed?.();onLimit();};
  node.port.onmessage=event=>{
   if(event.data?.flushed){flushed?.();return;}
   if(closed)return;
   if(event.data?.limit){limit();return;}
   const data=event.data as Float32Array;if(!(data instanceof Float32Array))return;
   const remaining=max-count;
   if(remaining>0&&data.length){
    const frame=data.length>remaining?data.slice(0,remaining):data;
    chunks.push(frame);count+=frame.length;
    let energy=0;for(const sample of frame)energy+=sample*sample;
    onLevel?.(Math.sqrt(energy/frame.length),count/rate);
   }
   if(count>=max)limit();
  };
  let stopping=false;
  stream.getAudioTracks().forEach(track=>track.addEventListener('ended',()=>{if(!closed&&!stopping){cancel();onInterrupted?.();}},{once:true}));
  await context.resume();
  async function recent(signal:AbortSignal){
   const pcm=new Float32Array(Math.min(count,8*rate));
   let remaining=pcm.length;
   for(let i=chunks.length-1;remaining>0;i--){
    const chunk=chunks[i],take=Math.min(remaining,chunk.length);
    remaining-=take;
    pcm.set(chunk.subarray(chunk.length-take),remaining);
   }
   if(pcm.some(sample=>sample!==0))return recordingWav(pcm,rate,signal);
  }
  return{limitSeconds:max/rate,cancel,recent,stop:async()=>{
   stopping=true;
   if(!closed)await new Promise<void>((resolve,reject)=>{
    const timer=setTimeout(()=>reject(Error('dictation-flush')),1500);
    flushed=()=>{clearTimeout(timer);resolve();};
    node?.port.postMessage('stop');
   }).finally(close);
   signal.throwIfAborted();
   const pcm=new Float32Array(count);
   let offset=0;
   for(const chunk of chunks){pcm.set(chunk,offset);offset+=chunk.length;}
   clearAudio();
   return recordingWav(pcm,rate,signal);
  }};
 }catch(error){signal.removeEventListener('abort',cancel);cancel();throw error;}
}
