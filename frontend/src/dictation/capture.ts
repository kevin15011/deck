import {encodeWav16,resampleTo16k,speechAudio} from './audio-pcm';
import {PhraseDetector} from './phrases';

export type Capture={limitSeconds:number;stop():Promise<() => Promise<Uint8Array>>;cancel():void};
export const captureAvailable=()=>window.isSecureContext&&!!navigator.mediaDevices?.getUserMedia&&typeof AudioWorkletNode!=='undefined';
type Phrase = (encode: () => Promise<Uint8Array | undefined>) => void;

/** The permission promise may outlive cancellation. Always stop a late stream. */
export async function startCapture(signal:AbortSignal,onLimit:()=>void,onLevel?:(level:number)=>void,onInterrupted?:()=>void,onPhrase?:Phrase):Promise<Capture>{
 const stream=await navigator.mediaDevices.getUserMedia({audio:{channelCount:1,echoCancellation:true,noiseSuppression:true,autoGainControl:true}});
 if(signal.aborted){stream.getTracks().forEach(t=>t.stop());throw Error('Dictation cancelled');}
 let context:AudioContext;try{context=new AudioContext();}catch(error){stream.getTracks().forEach(t=>t.stop());throw error;}
 const chunks:Float32Array[]=[];
 const rate=context.sampleRate;
 let count=0,closed=false,node:AudioWorkletNode|undefined,flushed:(()=>void)|undefined;

 const close=()=>{if(closed)return;closed=true;stream.getTracks().forEach(t=>t.stop());node?.disconnect();void context.close();};
 const cancel=()=>{close();chunks.length=0;flushed?.();};
 signal.addEventListener('abort',cancel,{once:true});
 const encode=async(start:number,end:number,phrase=false)=>{
  signal.throwIfAborted();
  const pcm=new Float32Array(end-start);
  let offset=0;
  for(const chunk of chunks){
   const next=offset+chunk.length;
   if(next>start)pcm.set(chunk.subarray(Math.max(0,start-offset),Math.min(chunk.length,end-offset)),Math.max(0,offset-start));
   if(next>=end)break;
   offset=next;
  }
  const converted=new Float32Array(Math.floor(pcm.length*16000/rate));
  let cursor=0;
  // Yield between one-second blocks so long clips remain cancellable during conversion.
  for(let i=0;i<pcm.length;i+=rate){
   signal.throwIfAborted();
   const part=resampleTo16k(pcm.subarray(i,i+rate),rate);
   converted.set(part,cursor);cursor+=part.length;
   await new Promise<void>(resolve=>setTimeout(resolve,0));
  }
  signal.throwIfAborted();
  const audio=speechAudio(converted);
  if(audio.length>=4800)return encodeWav16(audio);
  if(phrase&&audio.length){
   const padded=new Float32Array(4800);
   padded.set(audio);
   return encodeWav16(padded);
  }
 };
 const detector=onPhrase&&new PhraseDetector(rate,({start,end})=>onPhrase(()=>encode(start,end,true)));
 try{
  if(rate>192000)throw Error('Unsupported microphone sample rate');
  await context.audioWorklet.addModule('/dictation-worklet.js');if(signal.aborted)throw Error('Dictation cancelled');
  node=new AudioWorkletNode(context,'deck-dictation-capture');
  const source=context.createMediaStreamSource(stream);source.connect(node);node.connect(context.destination);
  const max=Math.min(rate*300,16000000);
  const limit=()=>{close();onLimit();};
  node.port.onmessage=event=>{
   if(event.data?.flushed){flushed?.();return;}
   if(closed)return;
   if(event.data?.limit){limit();return;}
   const data=event.data as Float32Array;if(!(data instanceof Float32Array))return;
   const remaining=max-count;
   if(remaining>0&&data.length){
    const frame=data.length>remaining?data.slice(0,remaining):data;
    chunks.push(frame);count+=frame.length;detector?.push(frame);
    let energy=0;for(const sample of frame)energy+=sample*sample;
    onLevel?.(Math.sqrt(energy/frame.length));
   }
   if(count>=max)limit();
  };
  let stopping=false;
  stream.getAudioTracks().forEach(track=>track.addEventListener('ended',()=>{if(!closed&&!stopping){cancel();onInterrupted?.();}},{once:true}));
  await context.resume();
  return{limitSeconds:max/rate,cancel,stop:async()=>{
   stopping=true;
   stream.getTracks().forEach(t=>t.stop());
   if(!closed)await new Promise<void>(resolve=>{const timer=setTimeout(resolve,250);flushed=()=>{clearTimeout(timer);resolve();};node?.port.postMessage('stop');});
   close();signal.throwIfAborted();detector?.finish();
   return async()=>{
    const bytes=await encode(0,count);
    if(!bytes)throw Error('No speech detected. Try again.');
    return bytes;
   };
  }};
 }catch(error){signal.removeEventListener('abort',cancel);cancel();throw error;}
}
