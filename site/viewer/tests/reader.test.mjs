import assert from "node:assert/strict";
import test from "node:test";
import "../reader.js";

test("a slice may split a code point, a line, or a terminating newline", async () => {
  const file = new Blob(["one\nΔ\n\nthree\n"]);
  for (const size of [1, 2, 3, 8, 512]) {
    const lines = [];
    const progress = [];
    await readSessionLines(file, line => lines.push(line), end => progress.push(end), size);
    assert.deepEqual(lines, ["one", "Δ", "", "three"]);
    assert.equal(progress.at(-1), file.size);
  }
});

test("a final fragment reaches the parser and a rejected row stops the read", async () => {
  const lines = [];
  await readSessionLines(new Blob(["one\ntw"]), line => lines.push(line), () => {});
  assert.deepEqual(lines, ["one", "tw"]);
  lines.length = 0;
  await readSessionLines(new Blob(["one\ntwo\nthree"]), line => {
    lines.push(line);
    return line !== "two";
  }, () => {});
  assert.deepEqual(lines, ["one", "two"]);
});

test("a UTF-8 decoding failure preserves complete earlier lines", async () => {
  const lines = [];
  const file = new Blob(["one\ntwo\n", Uint8Array.of(255), "\nlater"]);
  await assert.rejects(readSessionLines(file, line => lines.push(line), () => {}), TypeError);
  assert.deepEqual(lines, ["one", "two"]);
});
