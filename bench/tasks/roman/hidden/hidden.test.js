import test from 'node:test';
import assert from 'node:assert/strict';
import { toRoman } from './toRoman.js';

test('hidden', () => {
  assert.equal(toRoman(1994), 'MCMXCIV');
  assert.equal(toRoman(3999), 'MMMCMXCIX');
  for (const bad of [0, 4000, 1.5, -1]) assert.throws(() => toRoman(bad), RangeError);
});
