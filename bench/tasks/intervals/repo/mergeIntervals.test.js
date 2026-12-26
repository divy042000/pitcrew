import test from 'node:test';
import assert from 'node:assert/strict';
import { mergeIntervals } from './mergeIntervals.js';

test('example', () => {
  assert.deepEqual(mergeIntervals([[1, 3], [2, 4]]), [[1, 4]]);
});
