import test from 'node:test';
import assert from 'node:assert/strict';
import { LruCache } from './LruCache.js';

test('example', () => {
  const c = new LruCache(1); c.set('a', 1); assert.equal(c.get('a'), 1);
});
