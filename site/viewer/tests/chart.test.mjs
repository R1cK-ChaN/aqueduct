import assert from "node:assert/strict";
import { test } from "node:test";
import geometry from "../chart.js";

const { timelineScale, fitTimeline, zoomTimeline, durationLabel } = geometry;

test("pixel coordinates preserve adjacent units well beyond safe integers", () => {
    const base = 9_007_199_254_740_999_999n;
    for (const start of [base, -base]) {
        const scale = timelineScale(start, start + 2n, 200);
        assert.equal(scale.pixelAt(start + 1n), 100);
        assert.equal(scale.valueAt(100), start + 1n);
        assert.equal(scale.valueAt(-5), start);
        assert.equal(scale.valueAt(205), start + 2n);
    }
});

test("zoom preserves the pointer anchor and pan stays inside the session", () => {
    const bounds = [-100n, 300n];
    assert.deepEqual(zoomTimeline(bounds, bounds, 200n, true), [50n, 250n]);
    assert.deepEqual(zoomTimeline(bounds, [50n, 250n], 200n, false), bounds);
    assert.deepEqual(fitTimeline(bounds, 400n, 25n), [275n, 300n]);
    assert.deepEqual(fitTimeline(bounds, -200n, 25n), [-100n, -75n]);
    assert.deepEqual(zoomTimeline(bounds, [42n, 43n], 42n, true), [42n, 43n]);
});

test("a single timestamp or a flat account series maps to the panel center", () => {
    assert.equal(timelineScale(0n, 0n, 120).pixelAt(0n), 60);
    assert.equal(timelineScale(-3n, -3n, 200).valueAt(4), -3n);
    assert.deepEqual(zoomTimeline([42n, 42n], [42n, 42n], 42n, false), [42n, 42n]);
});

test("elapsed labels share one unit across the visible time axis", () => {
    assert.equal(durationLabel(1_500_000n, 3_000_000n), "1.5 ms");
    assert.equal(durationLabel(0n, 3_000_000n), "0 ms");
    assert.equal(durationLabel(1n, 2n), "1 ns");
});
