import type {DictationResult} from './contract';

const words = (text: string) => [...text.matchAll(/[\p{L}\p{N}\p{M}]+/gu)];
function joinPhrases(previous: string, next: string) {
 const ending = previous.slice(-1024);
 const left = words(ending), right = words(next);
 for (let count = Math.min(left.length, right.length, 32); count >= 3; count--) {
  const start = left.length - count;
  if (!right.slice(0, count).every((word, i) => word[0].toLowerCase() === left[start + i]![0].toLowerCase())) continue;
  const repeated = right[count - 1]!;
  if (count === right.length) return previous;
  const suffix = next.slice(repeated.index + repeated[0].length).trimStart();
  const last = left[left.length - 1]!;
  const prefixEnd = previous.length - ending.length + last.index + last[0].length;
  return previous.slice(0, prefixEnd) + (/^[.,;:!?]/u.test(suffix) ? '' : ' ') + suffix;
 }
 return [previous, next.trim()].filter(Boolean).join(' ');
}

type Transcribe = (wav: Uint8Array, phrase?: {sequence:number; prompt:string}) => Promise<DictationResult>;

export class PhraseStream {
 private pending = Promise.resolve();
 private sequence = 0;
 private accepted = 0;
 private text = '';
 private failed = false;

 constructor(
  private readonly signal: AbortSignal,
  private readonly transcribe: Transcribe,
  private readonly preview: (text: string) => void,
 ) {}

 enqueue(encode: () => Promise<Uint8Array | undefined>) {
  if (this.failed || this.signal.aborted) return;
  this.pending = this.pending.then(async () => {
   if (this.failed || this.signal.aborted) return;
   const wav = await encode();
   if (!wav || this.signal.aborted) return;
   const sequence = this.sequence++;
   const prompt = this.text.slice(-192);
   const result = await this.transcribe(wav, {sequence, prompt});
   if (this.signal.aborted) return;
   if (result.sequence !== sequence || this.accepted !== sequence) throw Error('dictation-phrase-order');
   this.accepted++;
   this.text = joinPhrases(this.text, result.text);
   this.preview(this.text);
  }).catch(() => {
   this.failed = true;
   if (!this.signal.aborted) this.preview('');
  });
 }

 async finish(full: () => Promise<Uint8Array>) {
  await this.pending;
  this.signal.throwIfAborted();
  if (!this.failed && this.accepted) return this.text;

  const wav = await full();
  for (let retry = 0; ; retry++) {
   this.signal.throwIfAborted();
   try {
    return (await this.transcribe(wav)).text;
   } catch (error) {
    // A closed HTTP connection can settle before the host finishes reaping Whisper.
    if (!this.failed || !(error instanceof Error) || error.message !== 'dictation-busy' || retry === 5) throw error;
    await new Promise<void>(resolve => setTimeout(resolve, 100 * (retry + 1)));
   }
  }
 }
}
