import { expect, test } from 'bun:test';
import { insertMarkers, remapMarkers, recallPositions } from './image-markers';

test('paste at a caret or over a selection separates words and preserves surrounding whitespace', () => {
 expect(insertMarkers('ab', 1, 1, [1])).toEqual({ text: 'a [Image 1] b', caret: 12 });
 expect(insertMarkers('a\nold  b', 2, 5, [2, 3])).toEqual({ text: 'a\n[Image 2] [Image 3]  b', caret: 21 });
 expect(insertMarkers('old', 0, 3, [1], 'caption')).toEqual({ text: 'caption [Image 1]', caret: 17 });
});

test('removal changes only attached markers, including repeats, in one pass', () => {
 expect(remapMarkers('[Image 2] and [Image 1] here\n[Image 1] [Image 3]  [Image 9]', [0, 1, 2]))
  .toBe('[Image 1] and here\n[Image 2]  [Image 9]');
 expect(remapMarkers('  keep  \n[Image 9]', [0])).toBe('  keep  \n[Image 9]');
});

test('recall includes incomplete drafts and reuses existing and repeated IDs', () => {
 const positions = recallPositions([undefined, 'b'], ['a', 'b', 'a']);
 expect(positions).toEqual([3, 2, 3]);
 expect(remapMarkers('[Image 1] [Image 2] [Image 3]', positions)).toBe('[Image 3] [Image 2] [Image 3]');
});

test('paste leaves closing punctuation attached and removal restores original word boundaries', () => {
 expect(insertMarkers('See.', 3, 3, [1])).toEqual({text: 'See [Image 1].', caret: 13});
 expect(remapMarkers('See [Image 1].', [0])).toBe('See.');
 expect(remapMarkers('a [Image 1] b', [0], {left: true, right: true})).toBe('ab');
 expect(remapMarkers('a  [Image 1]  b', [0], {left: false, right: false})).toBe('a    b');
});
