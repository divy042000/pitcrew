import test from 'node:test';
import assert from 'node:assert/strict';
import { mergeIntervals } from './mergeIntervals.js';

test('hidden', () => {
  const input = [[5, 6], [1, 2], [2, 3], [10, 12], [11, 11]];
  const copy = structuredClone(input);
  assert.deepEqual(mergeIntervals(input), [[1, 3], [5, 6], [10, 12]]);
  assert.deepEqual(input, copy);
  assert.deepEqual(mergeIntervals([]), []);
});
