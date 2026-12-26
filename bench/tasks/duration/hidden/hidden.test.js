import test from 'node:test';
import assert from 'node:assert/strict';
import { parseDuration } from './parseDuration.js';

test('hidden', () => {
  assert.equal(parseDuration('45s'), 45);
  assert.equal(parseDuration('2h5s'), 7205);
  for (const bad of ['', '10', '1m1h', 'h', '1x', '1h 2m']) assert.throws(() => parseDuration(bad), Error, bad);
});
