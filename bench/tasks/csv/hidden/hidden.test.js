import test from 'node:test';
import assert from 'node:assert/strict';
import { parseCsvLine } from './parseCsvLine.js';

test('hidden', () => {
  assert.deepEqual(parseCsvLine('"a,b",c'), ['a,b', 'c']);
  assert.deepEqual(parseCsvLine('"say ""hi""",'), ['say "hi"', '']);
  assert.deepEqual(parseCsvLine(''), ['']);
});
