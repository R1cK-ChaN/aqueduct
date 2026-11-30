import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import '../session.mjs';

const fixtures = new URL('../../../crates/hl-backtest/tests/', import.meta.url);
const { createParser, fixed, formatFixed } = globalThis.sessionTools();

function readLines(name) {
  return readFileSync(new URL(name, fixtures), 'utf8').trimEnd().split('\n');
}

function parse(lines) {
  const parser = createParser();
  for (const line of lines) {
    parser.pushLine(typeof line === 'string' ? line : JSON.stringify(line));
  }
  parser.finish();
  return parser;
}

test('the sample is a byte copy of the sealed backtest fixture', () => {
  const fixture = readFileSync(new URL('expected-session.jsonl', fixtures));
  const sample = readFileSync(new URL('../sample-session.jsonl', import.meta.url));
  assert.deepEqual(sample, fixture);
});

test('the sealed fixture agrees with the recorded accounting', () => {
  const lines = readLines('expected-session.jsonl');
  const session = parse(lines);
  assert.equal(session.error, null);
  assert.equal(session.rows.length, lines.length);
  for (const key of ['position', 'cash', 'fees', 'notional']) {
    assert.equal(formatFixed(session.totals[key]), session.end.pnl[key]);
  }
});
