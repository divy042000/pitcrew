import test from 'node:test';
import assert from 'node:assert/strict';
import { median } from './median.js';

test('hidden', () => {
  const input = [10, 9, 1, 2];
  assert.equal(median(input), 5.5);
  assert.deepEqual(input, [10, 9, 1, 2]);
  assert.equal(median([]), null);
  assert.equal(median([100, 9, 20]), 20);
});
