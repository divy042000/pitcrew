import test from 'node:test';
import assert from 'node:assert/strict';
import { groupBy } from './groupBy.js';

test('hidden', () => {
  const g = groupBy([1, 2, 3], (n) => n % 2 ? 'odd' : 'even');
  assert.deepEqual(g.odd, [1, 3]);
  const s = groupBy(['constructor', '__proto__'], (x) => x);
  assert.deepEqual(s['constructor'], ['constructor']);
  assert.deepEqual(s['__proto__'], ['__proto__']);
});
