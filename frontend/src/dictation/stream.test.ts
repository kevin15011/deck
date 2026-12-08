import {expect,test} from 'bun:test';
import {PhraseStream} from './stream';
import type {DictationResult} from './contract';

const audio = (marker: number) => async () => Uint8Array.of(marker);
const result = (text: string, sequence?: number): DictationResult => ({
 ok:true, text, modelId:'large-v3-turbo-q5_0', audioMs:2000, elapsedMs:10, sequence,
});

test('phrases run serially with text continuity and overlapping words appear once', async () => {
 const controller = new AbortController();
 const preview: string[] = [];
 const calls: unknown[] = [];
 const first = Promise.withResolvers<DictationResult>();
 const entered = Promise.withResolvers<void>();
 const stream = new PhraseStream(controller.signal, async (wav, phrase) => {
  calls.push([wav[0],phrase]);
  if (wav[0] === 1) {
   entered.resolve();
   return first.promise;
  }
  return result('The meeting minutes, then we left.',phrase?.sequence);
 }, text=>preview.push(text));

 stream.enqueue(audio(1));
 stream.enqueue(audio(2));
 await entered.promise;
 expect(calls).toEqual([[1,{sequence:0,prompt:''}]]);
 first.resolve(result('I read the meeting minutes.',0));
 expect(await stream.finish(audio(9))).toBe('I read the meeting minutes, then we left.');
 expect(calls[1]).toEqual([2,{sequence:1,prompt:'I read the meeting minutes.'}]);
 expect(preview).toEqual(['I read the meeting minutes.', 'I read the meeting minutes, then we left.']);
 expect(calls).toHaveLength(2);
});

test('an out-of-order result clears the preview and uses one full recording', async () => {
 const preview: string[] = [];
 const calls: number[] = [];
 const stream = new PhraseStream(new AbortController().signal, async (wav, phrase) => {
  calls.push(wav[0]!);
  if (!phrase) return result('Recovery transcript');
  return result('Partial phrase', wav[0] === 1 ? 0 : 4);
 }, text=>preview.push(text));
 stream.enqueue(audio(1));
 stream.enqueue(audio(2));
 stream.enqueue(audio(3));
 expect(await stream.finish(audio(9))).toBe('Recovery transcript');
 expect(preview).toEqual(['Partial phrase','']);
 expect(calls).toEqual([1,2,9]);
});

test('cancel discards queued phrases, previews and fallback', async () => {
 const controller = new AbortController();
 const calls: number[] = [];
 const preview: string[] = [];
 const inflight = Promise.withResolvers<DictationResult>();
 const entered = Promise.withResolvers<void>();
 const stream = new PhraseStream(controller.signal, async wav => {
  calls.push(wav[0]!);
  entered.resolve();
  return inflight.promise;
 }, text=>preview.push(text));

 stream.enqueue(audio(1));
 stream.enqueue(audio(2));
 await entered.promise;
 controller.abort();
 inflight.resolve(result('late phrase',0));
 await expect(stream.finish(audio(9))).rejects.toThrow();
 expect(calls).toEqual([1]);
 expect(preview).toEqual([]);
});
