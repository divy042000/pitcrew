import test from 'node:test';
import assert from 'node:assert/strict';
import { slugify } from './slugify.js';

test('hidden', () => {
  assert.equal(slugify('  Crème brûlée!! '), 'creme-brulee');
  assert.equal(slugify('a__b--c'), 'a-b-c');
  assert.equal(slugify('***'), '');
});
