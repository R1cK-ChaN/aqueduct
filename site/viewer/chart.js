// Only the projected distance is converted to a Number. Time and account
// values can differ by a single unit far beyond the Number precision limit.
function timelineScale(low, high, pixels) {
    const subpixels = BigInt(Math.max(1, Math.round(pixels * 64)));
    return {
        pixelAt(value) {
            if (low === high) return pixels / 2;
            return Number((value - low) * subpixels / (high - low)) / 64;
        },
        valueAt(pixel) {
            const clipped = Math.max(0, Math.min(pixel, pixels));
            return low + (high - low) * BigInt(Math.round(clipped * 64)) / subpixels;
        },
    };
}

function fitTimeline([low, high], start, span) {
    if (low === high) return [low, high];
    if (span < 1n) span = 1n;
    if (span > high - low) span = high - low;
    if (start < low) start = low;
    if (start > high - span) start = high - span;
    return [start, start + span];
}

function zoomTimeline(bounds, [start, stop], anchor, zoomIn) {
    const span = stop - start;
    if (span <= 1n && zoomIn || span === 0n) return [start, stop];
    const newSpan = zoomIn ? span / 2n : span * 2n;
    const left = anchor - (anchor - start) * newSpan / span;
    return fitTimeline(bounds, left, newSpan);
}

function durationLabel(ns, span) {
    const units = [[1_000_000_000n, "s"], [1_000_000n, "ms"], [1_000n, "µs"], [1n, "ns"]];
    const [unit, label] = units.find(([scale]) => span >= scale) || units.at(-1);
    const fraction = ((ns % unit) * 1000n / unit).toString().padStart(3, "0").replace(/0+$/, "");
    return (ns / unit).toString() + (fraction ? "." + fraction : "") + " " + label;
}

// The browser uses these functions directly from the classic script.
if (typeof module !== "undefined") {
    module.exports = { timelineScale, fitTimeline, zoomTimeline, durationLabel };
}
