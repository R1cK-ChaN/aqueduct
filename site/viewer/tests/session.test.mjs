import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const fixtures = new URL('../../../crates/hl-backtest/tests/', import.meta.url);

test('the sample is a byte copy of the sealed backtest fixture', () => {
  const fixture = readFileSync(new URL('expected-session.jsonl', fixtures));
  const sample = readFileSync(new URL('../sample-session.jsonl', import.meta.url));
  assert.deepEqual(sample, fixture);
});
