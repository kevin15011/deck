import {expect,test} from 'bun:test';
import {PhraseDetector} from './phrases';

const rate=16000;
function feed(detector: PhraseDetector, seconds: number, amplitude: number) {
 const pcm = new Float32Array(Math.round(rate * seconds)).fill(amplitude);
 for (let i=0; i<pcm.length; i+=4096) detector.push(pcm.subarray(i, i+4096));
}

test('a natural pause releases the phrase before stop and stop emits only new speech', () => {
 const ranges: {start:number;end:number}[] = [];
 const detector = new PhraseDetector(rate, range=>ranges.push(range));
 feed(detector,.4,0);
 feed(detector,2,.1);
 feed(detector,.68,0);
 expect(ranges).toHaveLength(0);
 feed(detector,.02,0);
 expect(ranges).toEqual([{start:.2*rate,end:2.6*rate}]);
 feed(detector,.5,.1);
 detector.finish();
 expect(ranges[1]).toEqual({start:3.1*rate,end:3.6*rate});
});

test('short speech waits for more audio and pure silence never emits a phrase', () => {
 const ranges: unknown[] = [];
 const detector = new PhraseDetector(rate, range=>ranges.push(range));
 feed(detector,25,.001);
 expect(ranges).toHaveLength(0);
 feed(detector,.5,.1);
 feed(detector,1,0);
 expect(ranges).toHaveLength(0);
 detector.finish();
 expect(ranges).toHaveLength(1);
});

test('continuous speech is capped at twenty seconds without dropping the tail', () => {
 const ranges: {start:number;end:number}[] = [];
 const detector = new PhraseDetector(rate, range=>ranges.push(range));
 feed(detector,24,.1);
 expect(ranges).toEqual([{start:0,end:20*rate}]);
 detector.finish();
 expect(ranges[1]).toEqual({start:20*rate,end:24*rate});
});
