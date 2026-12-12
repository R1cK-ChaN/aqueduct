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

const examples = new URL('../../../docs/session-file-conformance.json', import.meta.url);
for (const example of JSON.parse(readFileSync(examples, 'utf8'))) {
  test('session file conformance: ' + example.name, () => {
    const lines = readLines(example.fixture);
    if (example.start_fixture) lines[0] = readLines(example.start_fixture)[0];
    if (example.replace) {
      const [before, after] = example.replace;
      const line = lines[example.at];
      assert.equal(line.split(before).length, 2);
      lines[example.at] = line.replace(before, () => after);
    } else if (example.insert) {
      lines.splice(example.at, 0, example.insert);
    }
    const session = parse(lines);
    if (example.valid) {
      assert.equal(session.error, null);
      assert.equal(session.rows.length, lines.length);
    } else {
      assert.equal(session.error?.line, example.at + 1, example.rule);
      assert.equal(session.rows.length, example.at);
    }
  });
}

const start = {
  kind: 'start', schema_version: 1, commit: 'unknown', dirty: true,
  driver: 'paper', network: 'testnet', source: 'synthetic', coin: 'SYNTH',
  instrument: '19', process_start_wall_ns: '0', strategy_name: 'example', strategy_tag: '1',
  strategy: {}, sim: { model: 'strict_trade_through', order_latency_ns: '0',
    report_latency_ns: '0', maker_fee_bps: '0', min_order_notional_usd: '0' },
};
const cloid = '0x000000000000000000000000000000ab';
const timer = { kind: 'timer_fired', seq: '0', timer_id: '1', ts_local_ns: '20' };
const diagnostic = {
  kind: 'diagnostic', minute_start_ns: '0', callbacks: 1, first_input: '0', last_input: '0',
  max_lag_ns: '2', max_lag_input: '0', max_duration_ns: '1', max_duration_input: '0',
  resident_memory_bytes: null,
};

function fill(seq, changes = {}) {
  return { kind: 'report', seq, ts_local_ns: seq, ts_exch_ns: seq, instrument: start.instrument,
    cloid, variant: 'filled', tid: seq, oid: '1', side: 'buy', px: '10.125', qty: '1.25',
    liquidity: 'maker', fee: '-0.0125', ...changes };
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

test('an L2 decode gap retains the failed record position', () => {
  const gap = { kind: 'gap', seq: '0', cause: 'l2_decode_error', instrument: start.instrument,
    ts_local_ns: '20', raw: { file_index: '1', record_index: '12' } };
  const session = parse([start, gap]);
  assert.equal(session.error, null);
  assert.deepEqual(session.rows[1], gap);
});

test('checkpoint and diagnostic rows preserve the work sequence in sealed and open paper sessions', () => {
  const lines = readLines('checkpoint-session.jsonl');
  const recorded = parse(lines);
  assert.equal(recorded.error, null);
  assert.equal(recorded.rows.length, lines.length);
  assert.deepEqual(recorded.rows.filter(row => row.kind === 'checkpoint').map(row => row.last_seq), ['1', '2']);
  assert.equal(recorded.end.stop_ns, '172800002000000');
  for (const sealed of [true, false]) {
    const rows = sealed ? lines.slice() : lines.slice(0, -1);
    rows.splice(2, 0, diagnostic);
    const session = parse(rows);
    assert.equal(session.error, null);
    assert.equal(session.rows.length, rows.length);
    assert.equal(session.rows.filter(row => row.kind === 'checkpoint').length, 2);
    assert.deepEqual(session.rows[2], diagnostic);
    assert.equal(Boolean(session.end), sealed);
    assert.equal(session.totals.cash, 0n);
  }
});

test('version 2 preserves the ordered rules and their integer strings', () => {
  const rules = [
    { effective_from: '-100', sz_decimals: 2, asset_id: '17' },
    { effective_from: '9007199254740993', sz_decimals: 4, asset_id: '18446744073709551615' },
  ];
  const session = parse([{ ...start, schema_version: 2, rules }]);
  assert.equal(session.error, null);
  assert.deepEqual(session.start.rules, rules);
  assert.equal(session.end, null);
});

test('the schema version determines the presence and shape of the rule history', () => {
  const rule = { effective_from: '1', sz_decimals: 1, asset_id: '1' };
  const bad = [
    { ...start, schema_version: 3 },
    { ...start, rules: [rule] },
    { ...start, schema_version: 2 },
    ...[
      [], [rule, rule], [rule, { ...rule, effective_from: '0' }],
      [{ ...rule, effective_from: '9223372036854775808' }],
      [{ ...rule, asset_id: '18446744073709551616' }],
      [{ ...rule, asset_id: '01' }], [{ ...rule, sz_decimals: 7 }],
      [{ ...rule, effective_from: '-0' }], [{ ...rule, extra: '1' }],
      [{ asset_id: '1', effective_from: '1', sz_decimals: 1 }],
      [{ effective_from: '1', sz_decimals: 1 }],
    ].map(rules => ({ ...start, schema_version: 2, rules })),
  ];
  for (const row of bad) {
    const session = parse([row]);
    assert.equal(session.error.line, 1);
    assert.deepEqual(session.rows, []);
  }
});

test('a missing initial start, a repeated start and a row after end report their lines', () => {
  for (const rows of [[], [timer], [null], ['{}']]) {
    const session = parse(rows);
    assert.equal(session.error.line, 1);
    assert.equal(session.rows.length, 0);
  }
  const repeated = parse([start, start]);
  assert.deepEqual(repeated.rows, [start]);
  assert.equal(repeated.error.line, 2);
  const lines = readLines('expected-session.jsonl');
  const trailing = parse([...lines, timer]);
  assert.equal(trailing.rows.length, lines.length);
  assert.equal(trailing.error.line, lines.length + 1);
});

test('damaged rows report the offending line and keep the first error and valid prefix', () => {
  const cases = [
    ['{"kind":"ti', /invalid json/i], ['', /invalid json/i],
    [{ kind: 'unexpected' }, /unknown row kind/i],
    [{ kind: 'constructor' }, /unknown row kind/i],
    [{ kind: 'action', variant: 'unknown' }, /unknown action variant/i],
    [{ kind: 'report', variant: '__proto__' }, /unknown report variant/i],
    [{ ...timer, seq: '2' }, /expected seq 1, found 2/i],
    [{ ...timer, seq: '0' }, /expected seq 1, found 0/i],
    [{ kind: 'timer_fired', seq: '1', ts_local_ns: '20' }, /missing field.*timer_id/i],
  ];
  for (const [bad, message] of cases) {
    const session = parse([start, timer, bad, { ...timer, seq: '1' }]);
    assert.deepEqual(session.rows, [start, timer]);
    assert.equal(session.error.line, 3);
    assert.match(session.error.message, message);
    assert.equal(session.end, null);
  }

  const lines = readLines('expected-session.jsonl');
  lines.splice(3, 1);
  const deleted = parse(lines);
  assert.equal(deleted.error.line, 4);
  assert.match(deleted.error.message, /expected seq 2, found 3/i);
  assert.equal(deleted.rows.length, 3);
});

test('each documented row and variant requires its encoded fields, including nullables', () => {
  const rows = [
    ...readLines('expected-session.jsonl').map(line => JSON.parse(line)),
    ...readLines('checkpoint-session.jsonl').map(line => JSON.parse(line)),
    diagnostic,
  ];
  for (const row of rows) {
    const prefix = row.kind === 'start' ? [] : [start];
    for (const key of Object.keys(row)) {
      const damaged = { ...row };
      if (Object.hasOwn(row, 'seq')) damaged.seq = '0';
      delete damaged[key];
      const session = parse([...prefix, damaged]);
      assert.equal(session.error?.line, prefix.length + 1, row.kind + ' without ' + key);
      assert.match(session.error.message, /missing field/i);
      assert.deepEqual(session.rows, prefix);
    }
  }
});

test('missing nested fields identify the path through the boundary or simulator', () => {
  const checkpoint = JSON.parse(readLines('checkpoint-session.jsonl')[4]);
  delete checkpoint.manifest[0].file_seq;
  assert.match(parse([start, checkpoint]).error.message, /manifest\[0\]\.file_seq/);
  const end = JSON.parse(readLines('checkpoint-session.jsonl').at(-1));
  for (const [parent, key] of [['pnl', 'fees'], ['last_raw', 'file_index'], ['late_print_misses', 'trades']]) {
    const damaged = structuredClone(end);
    delete damaged[parent][key];
    assert.match(parse([start, damaged]).error.message, new RegExp(parent + '\\.' + key));
  }
  const missingFee = structuredClone(start);
  delete missingFee.sim.maker_fee_bps;
  assert.match(parse([missingFee]).error.message, /start\.sim\.maker_fee_bps/);
});

test('cash before fees, signed position, notional and fees follow each partial or complete fill', () => {
  const sale = '0x000000000000000000000000000000cd';
  const place = { kind: 'action', seq: '0', ts_local_ns: '0', variant: 'place',
    instrument: start.instrument, cloid, side: 'buy', px: '10.125', qty: '2.5', tif: 'gtc', reduce_only: false };
  const accepted = { kind: 'report', seq: '1', ts_local_ns: '1', ts_exch_ns: '1',
    instrument: start.instrument, cloid, variant: 'accepted', oid: '1' };
  const session = parse([
    start, place, accepted, fill('2'), fill('3'),
    { ...place, seq: '4', ts_local_ns: '4', cloid: sale, side: 'sell', px: '12.5', qty: '3' },
    { ...accepted, seq: '5', ts_local_ns: '5', ts_exch_ns: '5', cloid: sale, oid: '2' },
    fill('6', { cloid: sale, oid: '2', side: 'sell', px: '12.5', qty: '3', liquidity: 'taker', fee: '0.0375' }),
  ]);
  assert.equal(session.error, null);
  assert.deepEqual(session.fills.map(({ index, position, cash, fees, notional }) =>
    [index, ...[position, cash, fees, notional].map(formatFixed)]), [
    [3, '1.25', '-12.65625', '-0.0125', '12.65625'],
    [4, '2.5', '-25.3125', '-0.025', '25.3125'],
    [7, '-0.5', '12.1875', '0.0125', '62.8125'],
  ]);
  assert.equal(session.totals.cash, fixed('12.1875'));
  assert.equal(Object.hasOwn(session.totals, 'net'), false);
});

test('the smallest fixed-point unit survives large balances and signed formatting', () => {
  const session = parse([start, fill('0', { px: '90071992.54740993', qty: '1', fee: '-0.00000001' })]);
  assert.equal(session.error, null);
  assert.equal(session.totals.cash, -9007199254740993n);
  assert.equal(formatFixed(session.totals.cash), '-90071992.54740993');
  assert.equal(formatFixed(session.totals.fees), '-0.00000001');
  for (const bad of ['1e-8', '0.000000001', '1.10', '-0', '+1', '01', 1]) {
    assert.throws(() => fixed(bad));
  }
});

for (const [name, changes, message] of [
  ['an inexact price-size product', { px: '0.00000001', qty: '0.1' }, /inexact/],
  ['a negative quantity', { qty: '-1' }, /positive/],
]) {
  test(`a fill with ${name} preserves the previous balances`, () => {
    const session = parse([start, fill('0'), fill('1', changes)]);
    assert.equal(session.error.line, 3);
    assert.match(session.error.message, message);
    assert.equal(session.rows.length, 2);
    assert.equal(session.fills.length, 1);
    assert.equal(formatFixed(session.totals.cash), '-12.65625');
    assert.equal(formatFixed(session.totals.fees), '-0.0125');
  });
}
