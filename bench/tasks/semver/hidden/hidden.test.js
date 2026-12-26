import test from 'node:test';
import assert from 'node:assert/strict';
import { compareVersions } from './compareVersions.js';

test('hidden', () => {
  assert.equal(compareVersions('2.0.0', '2.0.0'), 0);
  assert.equal(compareVersions('1.0.0-alpha', '1.0.0'), -1);
  assert.equal(compareVersions('1.0.0-alpha.2', '1.0.0-alpha.10'), -1);
  assert.equal(compareVersions('1.0.0-alpha.1', '1.0.0-alpha'), 1);
  assert.equal(compareVersions('1.0.0-beta', '1.0.0-alpha'), 1);
});
