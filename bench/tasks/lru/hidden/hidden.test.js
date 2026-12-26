import test from 'node:test';
import assert from 'node:assert/strict';
import { LruCache } from './LruCache.js';

test('hidden', () => {
  const c = new LruCache(2);
  c.set('a', 1); c.set('b', 2); c.get('a'); c.set('c', 3);
  assert.equal(c.get('b'), undefined);
  assert.equal(c.get('a'), 1);
  c.set('a', 9); c.set('d', 4);
  assert.equal(c.get('c'), undefined);
  assert.equal(c.get('a'), 9);
});
