type SampleRange = {start: number; end: number};

/** Consume microphone PCM in fixed windows, regardless of worklet message size. */
export class PhraseDetector {
 private readonly window: number;
 private readonly pause: number;
 private readonly minimum: number;
 private readonly maximum: number;
 private readonly padding: number;
 private samples = 0;
 private windowSamples = 0;
 private energy = 0;
 private firstVoice = -1;
 private lastVoice = 0;
 private boundary = 0;

 constructor(rate: number, private readonly emit: (range: SampleRange) => void) {
  this.window = Math.round(rate * .02);
  this.pause = Math.round(rate * .7);
  this.minimum = Math.round(rate * 1.5);
  this.maximum = Math.round(rate * 20);
  this.padding = Math.round(rate * .2);
 }

 push(pcm: Float32Array) {
  for (const sample of pcm) {
   this.energy += sample * sample;
   this.samples++;
   if (++this.windowSamples === this.window) this.checkWindow();
  }
 }

 finish() {
  if (this.windowSamples) this.checkWindow();
  if (this.firstVoice >= 0) this.complete(Math.min(this.samples, this.lastVoice + this.padding));
 }

 private checkWindow() {
  if (Math.sqrt(this.energy / this.windowSamples) > .008) {
   if (this.firstVoice < 0) this.firstVoice = this.samples - this.windowSamples;
   this.lastVoice = this.samples;
  }
  this.energy = 0;
  this.windowSamples = 0;
  if (this.firstVoice < 0) return;

  const start = Math.max(this.boundary, this.firstVoice - this.padding);
  if (this.samples - start >= this.maximum) {
   this.complete(this.samples);
  } else if (this.lastVoice - this.firstVoice >= this.minimum && this.samples - this.lastVoice >= this.pause) {
   this.complete(this.lastVoice + this.padding);
  }
 }

 private complete(end: number) {
  const start = Math.max(this.boundary, this.firstVoice - this.padding);
  this.firstVoice = -1;
  this.boundary = this.samples;
  this.emit({start, end});
 }
}
