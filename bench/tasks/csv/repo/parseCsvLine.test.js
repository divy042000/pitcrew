import test from 'node:test';
import assert from 'node:assert/strict';
import { parseCsvLine } from './parseCsvLine.js';

test('example', () => {
  assert.deepEqual(parseCsvLine('a,b'), ['a', 'b']);
});
