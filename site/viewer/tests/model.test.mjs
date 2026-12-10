import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import "../session.mjs";
import "../model.js";

const tools = globalThis.sessionTools();
const { fixed } = tools;
const sample = readFileSync(new URL("../sample-session.jsonl", import.meta.url), "utf8")
  .trimEnd().split("\n").map(line => JSON.parse(line));

function project(rows) {
  const parser = tools.createParser();
  const model = globalThis.sessionModel(parser, tools);
  for (const row of rows) {
    assert.ok(parser.pushLine(JSON.stringify(row)), parser.error?.message);
    model.add(parser.rows.length - 1);
  }
  parser.finish();
  assert.equal(parser.error, null);
  return model;
}

test("the sample projects the strategy's accepted quotes, order lives and report counts", () => {
  const model = project(sample);
  const { counts, bounds, orderCount } = model.summary();
  assert.equal(orderCount, 4);
  assert.deepEqual(bounds, [1000000n, 23000000n]);
  assert.deepEqual(counts.rejections, { would_cross: 1, unknown_order: 2 });
  assert.deepEqual(counts.timers, { timer_set: 2, timer_fired: 1 });
  assert.equal(counts.gaps.truncated, 1);
  assert.equal(counts.actions.place, 4);
  assert.equal(counts.reports.filled, 1);
  const chart = model.chart(...bounds, 700);
  assert.deepEqual(chart.bid, [
    { time: bounds[0], value: null }, { time: 4000000n, value: fixed("99") },
    { time: 8000000n, value: fixed("98") }, { time: 21000000n, value: null },
  ]);
  assert.deepEqual(chart.ask, [
    { time: bounds[0], value: null }, { time: 4000000n, value: fixed("101") },
    { time: 9000000n, value: null },
  ]);
  assert.deepEqual(chart.marks.map(mark => mark.type), ["fill", "rejection", "rejection", "rejection"]);
  assert.equal(chart.position.at(-1).value, fixed("1"));
  assert.equal(chart.cash.at(-1).value, fixed("-99"));
  const zoom = model.chart(6500000n, 7500000n, 700);
  assert.deepEqual(zoom.bid, [{ time: 6500000n, value: fixed("99") }]);
  assert.deepEqual(zoom.cash, [{ time: 6500000n, value: fixed("-99") }]);
  assert.equal(zoom.marks.length, 0);
  assert.equal(model.nearest(6000000n), chart.marks[0].index);
  assert.equal(model.rowTime(0), bounds[0]);
  assert.equal(model.rowTime(sample.length - 1), bounds[1]);

  const canceled = model.orders({ state: "canceled", sort: "price" });
  assert.equal(canceled.total, 2);
  assert.deepEqual(canceled.items.map(o => o.price), ["98", "101"]);
  assert.match(canceled.items[0].life, /placed → accepted.*filled.*modified → canceled/);
  assert.match(canceled.items[1].life, /cancel rejected \(unknown_order\)/);
  const page = model.orders({ sort: "price", descending: true, offset: 1, limit: 1 });
  assert.deepEqual(page.items.map(o => o.price), ["101"]);
});

const a = "0x" + "a".repeat(32);
const b = "0x" + "b".repeat(32);
const c = "0x" + "c".repeat(32);
const anchor = 9007199254740993n;
const timeAt = i => anchor + BigInt(i);
const start = {
  ...sample[0], network: "testnet", coin: "SYNTH", instrument: "7",
  strategy_name: "test_quotes", strategy: {},
};

function synthetic(events) {
  const rows = events.map(([kind, variant, cloid, fields], index) => {
    const ts = timeAt(index).toString();
    const work = { kind, seq: String(index), ts_local_ns: ts };
    if (kind === "action") return { ...work, variant, instrument: "7", cloid, ...fields };
    return { ...work, ts_exch_ns: ts, instrument: "7", cloid, variant, ...fields };
  });
  return [start, ...rows];
}

function place(id, side, px, qty) {
  return ["action", "place", id, { side, px, qty, tif: "alo", reduce_only: false }];
}

function fill(id, side, px, qty, tid) {
  return ["report", "filled", id, { tid, oid: "1", side, px, qty, liquidity: "maker", fee: "0" }];
}

for (const [filled, remaining, state] of [
  ["0.5", "1.5", "partially filled"],
  ["2", "0", "filled"],
  ["0", "2", "accepted"],
]) {
  test(`acceptance with ${filled} of 2 filled leaves the order ${state}`, () => {
    const events = [place(a, "buy", "4", "2")];
    if (filled !== "0") events.push(fill(a, "buy", "4", filled, "1"));
    events.push(["report", "accepted", a, { oid: "1" }]);
    const model = project(synthetic(events));
    const [order] = model.orders().items;
    assert.equal(order.state, state);
    assert.equal(order.filled, filled);
    assert.equal(order.remaining, remaining);
    const chart = model.chart(...model.summary().bounds, 500);
    assert.equal(chart.bid.at(-1).value, remaining === "0" ? null : fixed("4"));
  });
}

test("partial fills, duplicate submissions and rejected edits preserve resting prices", () => {
  const model = project(synthetic([
    place(a, "buy", "4.00000001", "2"),
    ["report", "accepted", a, { oid: "1" }],
    place(b, "buy", "4.00000002", "3"),
    ["report", "accepted", b, { oid: "2" }],
    place(b, "sell", "7", "1"),
    ["report", "rejected", b, { reason: "duplicate_client_order_id" }],
    ["action", "modify", b, { px: "8", qty: "3" }],
    ["report", "modify_rejected", b, { reason: "would_cross" }],
    fill(b, "buy", "4.00000002", "1", "1"),
    ["action", "modify", b, { px: "3", qty: "1" }],
    ["report", "modified", b, { px: "3", qty: "1" }],
    ["report", "canceled", a, { reason: "venue" }],
    fill(b, "buy", "3", "1", "2"),
    ["report", "cancel_rejected", c, { reason: "unknown_order" }],
  ]));
  const chart = model.chart(...model.summary().bounds, 500);
  assert.deepEqual(chart.bid, [
    { time: timeAt(0), value: null }, { time: timeAt(1), value: fixed("4.00000001") },
    { time: timeAt(3), value: fixed("4.00000002") }, { time: timeAt(10), value: fixed("4.00000001") },
    { time: timeAt(11), value: fixed("3") }, { time: timeAt(12), value: null },
  ]);
  assert.deepEqual(chart.marks.map(({ type, price, side }) => [type, price, side]), [
    ["rejection", fixed("7"), "sell"], ["rejection", fixed("8"), "buy"],
    ["fill", fixed("4.00000002"), "buy"], ["fill", fixed("3"), "buy"], ["rejection", null, null],
  ]);
  assert.deepEqual(chart.cash.map(point => point.value), [0n, fixed("-4.00000002"), fixed("-7.00000002")]);
  assert.equal(model.nearest(timeAt(6)), 7);
  const [done] = model.orders({ state: "filled" }).items;
  assert.equal(done.cloid, b);
  assert.equal(done.filled, "2");
  assert.equal(done.remaining, "0");
});

test("a checkpoint written late stays selectable at its cutoff", () => {
  const rows = synthetic([place(a, "buy", "1", "1"), ["report", "accepted", a, { oid: "1" }]]);
  rows.push({
    kind: "checkpoint", cutoff_ns: "0", last_seq: null, last_raw: null,
    manifest: [], late_print_misses: { trades: 0, qty: "0" },
  });
  const model = project(rows);
  assert.deepEqual(model.summary().bounds, [0n, timeAt(1)]);
  assert.equal(model.nearest(0n), 3);
  assert.equal(model.nearest(timeAt(1)), 2);
});

test("dense chart windows retain extrema, distinct marker shapes, and exact mark counts", () => {
  const events = [];
  for (let i = 1; i <= 100; i++) {
    const side = i % 2 === 0 ? "buy" : "sell";
    events.push(fill(a, side, String(i), "1", String(i)));
  }
  events.push(["report", "cancel_rejected", c, { reason: "unknown_order" }]);
  const model = project(synthetic(events));
  const { bounds } = model.summary();
  const { marks, position, cash } = model.chart(...bounds, 1);
  assert.equal(marks.reduce((n, m) => n + m.count, 0), events.length);
  assert.deepEqual(marks.filter(m => m.side === "buy").map(m => m.price), [fixed("2"), fixed("100")]);
  assert.deepEqual(marks.filter(m => m.side === "sell").map(m => m.price), [fixed("1"), fixed("99")]);
  assert.ok(marks.some(m => m.type === "rejection" && m.price === null));
  assert.ok(position.some(p => p.value === fixed("-1")));
  assert.ok(cash.some(p => p.value === fixed("50")));
  assert.ok(cash.some(p => p.value === fixed("-50")));
  assert.ok(cash.length <= 6);
});
