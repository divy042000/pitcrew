import test from 'node:test';
import assert from 'node:assert/strict';
import { chunk } from './chunk.js';

test('hidden', () => {
  const input = [1, 2, 3, 4];
  assert.deepEqual(chunk(input, 4), [[1, 2, 3, 4]]);
  assert.deepEqual(input, [1, 2, 3, 4]);
  assert.deepEqual(chunk([], 3), []);
  for (const bad of [0, -1, 1.5]) assert.throws(() => chunk([1], bad), RangeError);
});
