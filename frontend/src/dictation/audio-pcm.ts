/** Windowed-sinc low-pass resampling; reject out-of-band energy before decimation. */
export function resampleTo16k(input:Float32Array,rate:number):Float32Array{
 if(!Number.isFinite(rate)||rate<8000||rate>192000)throw Error('Unsupported microphone sample rate');
 const length=Math.floor(input.length*16000/rate),out=new Float32Array(length);
 resampleBlock(input,rate,out,0,length);
 return out;
}
function resampleBlock(input:Float32Array,rate:number,out:Float32Array,start:number,end:number){
 const cutoff=Math.min(1,16000/rate)*.94,radius=32;
 for(let j=start;j<end;j++){const position=j*rate/16000,center=Math.floor(position);let sum=0,weight=0;
  for(let k=center-radius+1;k<=center+radius;k++){if(k<0||k>=input.length)continue;const d=k-position;if(Math.abs(d)>=radius)continue;const x=Math.PI*d*cutoff,w=(Math.abs(x)<1e-8?cutoff:Math.sin(x)/(Math.PI*d))*(.5+.5*Math.cos(Math.PI*d/radius));sum+=(Number.isFinite(input[k])?input[k]!:0)*w;weight+=w;}
  out[j]=weight?sum/weight:0;
 }
}
export function encodeWav16(pcm:Float32Array):Uint8Array{
 const bytes=new Uint8Array(44+pcm.length*2),v=new DataView(bytes.buffer),tag=(p:number,s:string)=>{for(let i=0;i<s.length;i++)bytes[p+i]=s.charCodeAt(i);};
 tag(0,'RIFF');v.setUint32(4,bytes.length-8,true);tag(8,'WAVE');tag(12,'fmt ');v.setUint32(16,16,true);v.setUint16(20,1,true);v.setUint16(22,1,true);v.setUint32(24,16000,true);v.setUint32(28,32000,true);v.setUint16(32,2,true);v.setUint16(34,16,true);tag(36,'data');v.setUint32(40,pcm.length*2,true);
 pcm.forEach((x,i)=>v.setInt16(44+i*2,Math.round(Math.max(-1,Math.min(1,Number.isFinite(x)?x:0))*(x<0?32768:32767)),true));return bytes;
}
/** Yield between blocks, keeping the filter window continuous across each boundary. */
export async function recordingWav(pcm:Float32Array,rate:number,signal:AbortSignal){
 signal.throwIfAborted();
 if(!pcm.some(x=>Number.isFinite(x)&&x!==0))throw Error('dictation-silence');
 if(pcm.length<rate*.3)throw Error('dictation-audio-too-short');
 const audio=new Float32Array(Math.floor(pcm.length*16000/rate));
 for(let i=0;i<audio.length;i+=16000){
  signal.throwIfAborted();
  if(rate===16000)audio.set(pcm.subarray(i,i+16000),i);
  else resampleBlock(pcm,rate,audio,i,Math.min(i+16000,audio.length));
  await new Promise<void>(resolve=>setTimeout(resolve,0));
 }
 signal.throwIfAborted();
 return encodeWav16(audio);
}
export function insertDictation(current:string,initial:string,selection:readonly[number,number]|undefined,text:string){
 text=text.trim();if(!text)return {draft:current,caret:undefined};
 const at=current===initial&&selection?Math.max(0,Math.min(current.length,selection[0])):current.length;
 const left=current.slice(0,at),right=current.slice(at);
 const prefix=left+(left&&!/\s$/.test(left)?' ':'')+text;
 return {caret:prefix.length,draft:prefix+(right&&!/^\s/.test(right)?' ':'')+right};
}
