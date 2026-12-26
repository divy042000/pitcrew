import test from 'node:test';
import assert from 'node:assert/strict';
import { parseDuration } from './parseDuration.js';

test('example', () => {
  assert.equal(parseDuration('1h30m'), 5400);
});
