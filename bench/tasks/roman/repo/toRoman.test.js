import test from 'node:test';
import assert from 'node:assert/strict';
import { toRoman } from './toRoman.js';

test('example', () => {
  assert.equal(toRoman(4), 'IV');
});
