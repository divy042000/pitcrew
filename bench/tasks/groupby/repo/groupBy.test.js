import test from 'node:test';
import assert from 'node:assert/strict';
import { groupBy } from './groupBy.js';

test('example', () => {
  assert.deepEqual(groupBy([{t:'a'}], 't').a, [{t:'a'}]);
});
