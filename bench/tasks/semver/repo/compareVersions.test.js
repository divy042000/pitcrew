import test from 'node:test';
import assert from 'node:assert/strict';
import { compareVersions } from './compareVersions.js';

test('example', () => {
  assert.equal(compareVersions('1.2.3', '1.10.0'), -1);
});
