import {expect,test} from 'bun:test';
import {recordingWav} from './audio-pcm';

test('one WAV preserves quiet boundaries, pauses and the tail after twenty seconds', async () => {
 const rate=16000;
 const pcm=new Float32Array(rate*24).fill(.001);
 pcm.fill(.1,rate,rate*3);
 pcm.fill(0,rate*3,rate*4);
 pcm.fill(.1,rate*4,rate*23);
 const wav=await recordingWav(pcm,rate,new AbortController().signal);
 const view=new DataView(wav.buffer);
 expect(view.getUint32(40,true)).toBe(pcm.length*2);
 const sample=(seconds:number)=>view.getInt16(44+seconds*rate*2,true);
 expect(sample(.1)).toBe(33);
 expect(sample(3.5)).toBe(0);
 expect(sample(20)).toBeGreaterThan(3000);
 expect(sample(23.9)).toBe(33);
});

test('short quiet speech survives while digital silence produces no upload', async () => {
 const signal=new AbortController().signal;
 await expect(recordingWav(new Float32Array(16000),16000,signal)).rejects.toThrow();
 const pcm=new Float32Array(4800).fill(.001);
 expect((await recordingWav(pcm,16000,signal)).length).toBe(44+9600);
});

test('cancellation during conversion discards the recording', async () => {
 const controller=new AbortController();
 const result=recordingWav(new Float32Array(96000).fill(.1),48000,controller.signal);
 controller.abort();
 await expect(result).rejects.toThrow();
});
