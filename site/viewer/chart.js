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
    if ((span <= 1n && zoomIn) || span === 0n) return [start, stop];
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

function timelineExtent(points, field = "value") {
    let low = null;
    let high = null;
    for (const point of points) {
        const value = point[field];
        if (value === null) continue;
        if (low === null || value < low) low = value;
        if (high === null || value > high) high = value;
    }
    return low === null ? null : [low, high];
}

function drawTimeline(canvas, range, data, format) {
    const ctx = canvas.getContext("2d");
    const { width, height } = canvas.getBoundingClientRect();
    const ratio = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    const style = getComputedStyle(canvas);
    const ink = style.getPropertyValue("--text");
    const muted = style.getPropertyValue("--muted");
    const rule = style.getPropertyValue("--rule");
    const accent = style.getPropertyValue("--accent");
    ctx.font = "12px " + style.fontFamily;

    const bid = timelineExtent(data.bid);
    const ask = timelineExtent(data.ask);
    const prices = [bid, ask, timelineExtent(data.marks, "price")].filter(Boolean);
    const price = prices.length ? [
        prices.reduce((min, [low]) => low < min ? low : min, prices[0][0]),
        prices.reduce((max, [, high]) => high > max ? high : max, prices[0][1]),
    ] : null;
    const position = timelineExtent(data.position);
    const cash = timelineExtent(data.cash);
    const ticks = [price, position, cash].filter(Boolean).flat();
    const labelWidth = Math.max(34, ...ticks.map(n => ctx.measureText(format(n)).width));
    const left = Math.min(labelWidth + 12, width * 0.35);
    const right = Math.max(left + 1, width - 10);
    const timeScale = timelineScale(...range, right - left);
    const x = time => left + timeScale.pixelAt(time);
    const plotHeight = height - 26;

    function line(x1, y1, x2, y2) {
        ctx.beginPath();
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2, y2);
        ctx.stroke();
    }

    function panel(title, top, bottom, limits) {
        ctx.textAlign = "left";
        ctx.fillStyle = ink;
        ctx.font = "600 12px " + style.fontFamily;
        ctx.fillText(title, 1, top + 14);
        ctx.font = "12px " + style.fontFamily;
        const upper = top + 29;
        const lower = bottom - 8;
        ctx.strokeStyle = rule;
        ctx.lineWidth = 1;
        line(left, upper, right, upper);
        line(left, lower, right, lower);
        if (!limits) return null;
        const [low, high] = limits;
        const scale = timelineScale(low, high, lower - upper);
        const y = value => lower - scale.pixelAt(value);
        ctx.fillStyle = muted;
        ctx.textAlign = "right";
        ctx.fillText(format(low), left - 7, y(low) + 4, left - 8);
        if (low !== high) ctx.fillText(format(high), left - 7, y(high) + 4, left - 8);
        return y;
    }

    const priceY = panel("Resting price (USD)", 0, plotHeight * 0.44, price);
    const positionY = panel("Position (base)", plotHeight * 0.44, plotHeight * 0.72, position);
    const cashY = panel("Trading cash (USD)", plotHeight * 0.72, plotHeight, cash);
    const [start, stop] = range;
    const mid = start + (stop - start) / 2n;
    const times = [...new Set([start, mid, stop])];
    for (const time of times) {
        const px = x(time);
        ctx.strokeStyle = rule;
        for (const [top, bottom] of [[0, 0.44], [0.44, 0.72], [0.72, 1]]) {
            line(px, top * plotHeight + 29, px, bottom * plotHeight - 8);
        }
        ctx.textAlign = start === stop ? "center" : time === start ? "left" : time === stop ? "right" : "center";
        ctx.fillStyle = muted;
        ctx.fillText(durationLabel(time - start, stop - start), px, height - 6, (right - left) / times.length);
    }

    function steps(points, y, color, dashed = false) {
        if (!y) return;
        ctx.beginPath();
        ctx.strokeStyle = color;
        ctx.lineWidth = 2;
        ctx.setLineDash(dashed ? [6, 4] : []);
        let previous = null;
        for (const { time, value } of points) {
            const px = x(time);
            if (previous !== null) ctx.lineTo(px, y(previous));
            if (value !== null) {
                if (previous === null) ctx.moveTo(px, y(value));
                else ctx.lineTo(px, y(value));
            }
            previous = value;
        }
        if (previous !== null) {
            ctx.lineTo(x(stop), y(previous));
            if (start === stop) ctx.lineTo(x(stop) + 1, y(previous));
        }
        ctx.stroke();
        ctx.setLineDash([]);
    }

    steps(data.bid, priceY, accent);
    steps(data.ask, priceY, ink, true);
    steps(data.position, positionY, accent);
    steps(data.cash, cashY, ink);

    const hits = [];
    for (const mark of data.marks) {
        const px = x(mark.time);
        // A rejection can lack a known order price. Its cross sits above the price grid.
        const py = mark.price === null ? 22 : priceY(mark.price);
        ctx.lineWidth = 2;
        ctx.strokeStyle = mark.type === "fill" && mark.side === "buy" ? accent : ink;
        if (mark.type === "rejection") {
            line(px - 4, py - 4, px + 4, py + 4);
            line(px + 4, py - 4, px - 4, py + 4);
        } else {
            const direction = mark.side === "buy" ? -1 : 1;
            ctx.beginPath();
            ctx.moveTo(px, py + direction * 6);
            ctx.lineTo(px - 5, py - direction * 4);
            ctx.lineTo(px + 5, py - direction * 4);
            ctx.closePath();
            ctx.fillStyle = mark.side === "buy" ? accent : style.getPropertyValue("--bg");
            ctx.fill();
            ctx.stroke();
        }
        hits.push({ x: px, y: py, mark });
    }
    if (!price) {
        ctx.fillStyle = muted;
        ctx.textAlign = "center";
        ctx.fillText("No priced activity in view", (left + right) / 2, plotHeight * 0.24, right - left);
    }
    return { range, left, width: right - left, x, hits, bid, ask, position, cash };
}

function createTimeline(section, { requestChart, nearest, selectRow, describe }) {
    section.insertAdjacentHTML("beforeend", `
        <p id="timeline-summary" class="timeline-note"></p>
        <div class="timeline-body" hidden>
            <div class="timeline-controls" role="group" aria-label="Timeline view">
                <button type="button" data-view="in">Zoom in</button>
                <button type="button" data-view="out">Zoom out</button>
                <button type="button" data-view="earlier">Pan earlier</button>
                <button type="button" data-view="later">Pan later</button>
                <button type="button" data-view="full">Full range</button>
            </div>
            <ul class="timeline-key" aria-label="Timeline legend">
                <li><i class="bid-key" aria-hidden="true"></i>Resting bid</li>
                <li><i class="ask-key" aria-hidden="true"></i>Resting ask</li>
                <li><b aria-hidden="true">▲</b>Buy fill</li>
                <li><b aria-hidden="true">▽</b>Sell fill</li>
                <li><b aria-hidden="true">×</b>Rejection</li>
            </ul>
            <div class="timeline-plot">
                <canvas tabindex="0" role="group" aria-label="Interactive session timeline"
                    aria-describedby="timeline-summary timeline-window timeline-help"></canvas>
                <span class="timeline-selected" hidden></span>
                <span class="timeline-hover" hidden></span>
            </div>
            <p id="timeline-window" class="timeline-note" role="status"></p>
            <p class="timeline-readout" aria-live="polite"></p>
            <p id="timeline-help" class="timeline-note">Click to select a row or drag to pan.
                With the chart focused, scroll or press + or − to zoom, use the arrow keys to pan,
                and press Enter to select the row nearest the center.</p>
        </div>`);

    const summary = section.querySelector("#timeline-summary");
    const body = section.querySelector(".timeline-body");
    const canvas = section.querySelector("canvas");
    const timeWindow = section.querySelector("#timeline-window");
    const readout = section.querySelector(".timeline-readout");
    const selectedLine = section.querySelector(".timeline-selected");
    const hoverLine = section.querySelector(".timeline-hover");
    const controls = section.querySelector(".timeline-controls");
    const { formatFixed } = sessionTools();
    let bounds = null;
    let range = null;
    let plot = null;
    let selected = null;
    let hovered = null;
    let drag = null;
    let revision = 0;
    let loading = false;
    let frame = 0;
    let hoverToken = 0;
    let selectionToken = 0;

    function showCursor(line, detail) {
        const time = detail?.time;
        line.hidden = !plot || time == null || time < plot.range[0] || time > plot.range[1];
        if (!line.hidden) line.style.left = plot.x(time) + "px";
    }

    function showRows() {
        showCursor(selectedLine, selected);
        showCursor(hoverLine, hovered);
        const detail = hovered || selected;
        readout.setAttribute("aria-live", hovered ? "off" : "polite");
        if (!detail) {
            readout.textContent = "Point at the chart to inspect a row.";
            return;
        }
        const parts = ["Line " + (detail.index + 1)];
        const untimedStart = detail.row?.kind === "start" && detail.row.process_start_wall_ns === null;
        if (detail.time != null && !untimedStart) parts.push(detail.time + " ns");
        if (detail.row) parts.push([detail.row.kind, detail.row.variant, describe(detail.row)].filter(Boolean).join(" "));
        if (detail.count > 1) parts.push(detail.count + " marks in this column");
        readout.textContent = parts.join(" · ");
    }

    function rangeText(extent) {
        if (!extent) return "none";
        const [low, high] = extent;
        return low === high ? formatFixed(low) : formatFixed(low) + " to " + formatFixed(high);
    }

    async function render() {
        frame = 0;
        if (!range || !canvas.clientWidth) return;
        loading = true;
        const version = revision;
        try {
            const data = await requestChart(...range, canvas.clientWidth);
            if (revision !== version || !data) return;
            plot = drawTimeline(canvas, range, data, formatFixed);
            let fills = 0;
            let rejections = 0;
            for (const mark of data.marks) {
                if (mark.type === "fill") fills += mark.count;
                else rejections += mark.count;
            }
            summary.textContent = [
                "Resting bid " + rangeText(plot.bid) + ", resting ask " + rangeText(plot.ask) + ".",
                fills + (fills === 1 ? " fill" : " fills") + " and " +
                    rejections + (rejections === 1 ? " rejection" : " rejections") + " in view.",
                "Position " + rangeText(plot.position) + " base. Trading cash " + rangeText(plot.cash) + " USD.",
            ].join(" ");
            showRows();
        } catch (error) {
            if (revision === version) summary.textContent = "Could not draw the timeline. " + error.message;
        } finally {
            loading = false;
            if (revision !== version) schedule();
        }
    }

    function schedule() {
        if (range && !loading && !frame) frame = requestAnimationFrame(render);
    }

    function setRange(next) {
        if (!bounds || (range && next[0] === range[0] && next[1] === range[1])) return;
        range = next;
        revision++;
        hoverToken++;
        hovered = null;
        const [start, stop] = range;
        const span = stop - start;
        const full = start === bounds[0] && stop === bounds[1];
        const disabled = { in: span <= 1n, out: full, earlier: start === bounds[0], later: stop === bounds[1], full };
        for (const button of controls.querySelectorAll("button")) button.disabled = disabled[button.dataset.view];
        timeWindow.textContent = start === stop ? "Local time " + start + " ns."
            : "Local time " + start + " to " + stop + " ns. Ticks show elapsed time.";
        schedule();
    }

    function center() {
        return range[0] + (range[1] - range[0]) / 2n;
    }

    function move(action, anchor = center()) {
        if (action === "full") return setRange(bounds);
        if (action === "in" || action === "out") return setRange(zoomTimeline(bounds, range, anchor, action === "in"));
        const span = range[1] - range[0];
        const step = span / 4n || 1n;
        setRange(fitTimeline(bounds, range[0] + (action === "earlier" ? -step : step), span));
    }

    controls.addEventListener("click", event => {
        const action = event.target.closest("button")?.dataset.view;
        if (range && action) move(action);
    });

    function pointAt(event) {
        const box = canvas.getBoundingClientRect();
        const px = event.clientX - box.left;
        const py = event.clientY - box.top;
        const scale = timelineScale(...plot.range, plot.width);
        let mark = null;
        let distance = 8 * 8;
        for (const hit of plot.hits) {
            const next = (hit.x - px) ** 2 + (hit.y - py) ** 2;
            if (next <= distance) {
                distance = next;
                mark = hit.mark;
            }
        }
        return { time: mark?.time ?? scale.valueAt(px - plot.left), mark };
    }

    async function inspect(time, mark, select) {
        const token = select ? ++selectionToken : ++hoverToken;
        let detail;
        try {
            detail = await nearest(time, mark?.index);
        } catch (error) {
            if (token === (select ? selectionToken : hoverToken)) readout.textContent = error.message;
            return;
        }
        if (!detail || token !== (select ? selectionToken : hoverToken)) return;
        if (select) {
            selectRow(detail.index);
        } else {
            hovered = { ...detail, count: mark?.count };
            showRows();
        }
    }

    canvas.addEventListener("keydown", event => {
        if (!range) return;
        const action = { ArrowLeft: "earlier", ArrowRight: "later", "+": "in", "=": "in", "-": "out", Home: "full" }[event.key];
        if (action) {
            event.preventDefault();
            move(action);
        } else if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            inspect(center(), null, true);
        }
    });

    canvas.addEventListener("wheel", event => {
        if (!plot || (document.activeElement !== canvas && !event.ctrlKey)) return;
        event.preventDefault();
        if (event.deltaY) move(event.deltaY < 0 ? "in" : "out", pointAt(event).time);
    }, { passive: false });

    canvas.addEventListener("pointerdown", event => {
        if (!plot || !event.isPrimary || event.button !== 0) return;
        canvas.focus({ preventScroll: true });
        canvas.setPointerCapture(event.pointerId);
        drag = { id: event.pointerId, x: event.clientX, range, width: plot.width, moved: false };
    });

    canvas.addEventListener("pointermove", event => {
        if (!plot || !event.isPrimary) return;
        if (!drag) {
            const { time, mark } = pointAt(event);
            inspect(time, mark, false);
            return;
        }
        const dx = event.clientX - drag.x;
        if (Math.abs(dx) < 3 && !drag.moved) return;
        drag.moved = true;
        const [start, stop] = drag.range;
        const delta = (stop - start) * BigInt(Math.round(dx * 64)) / BigInt(Math.round(drag.width * 64));
        setRange(fitTimeline(bounds, start - delta, stop - start));
    });

    canvas.addEventListener("pointerup", event => {
        if (drag?.id !== event.pointerId) return;
        if (!drag.moved && plot) {
            const { time, mark } = pointAt(event);
            inspect(time, mark, true);
        }
        drag = null;
    });
    canvas.addEventListener("lostpointercapture", () => { drag = null; });
    canvas.addEventListener("pointerleave", () => {
        hoverToken++;
        hovered = null;
        showRows();
    });

    function resize() {
        revision++;
        schedule();
    }
    new ResizeObserver(resize).observe(canvas);
    window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", resize);

    function reset() {
        revision++;
        selectionToken++;
        hoverToken++;
        bounds = range = plot = selected = hovered = drag = null;
        body.hidden = true;
        summary.textContent = "";
        showRows();
    }

    reset();
    return {
        reset,
        setSession(session) {
            reset();
            bounds = session.bounds;
            if (bounds) {
                body.hidden = false;
                setRange(bounds);
            } else {
                summary.textContent = "No timed rows in this session.";
            }
        },
        select(index, time, row) {
            selectionToken++;
            hoverToken++;
            hovered = null;
            selected = index === null ? null : { index, time, row };
            if (range && time != null && (time < range[0] || time > range[1])) {
                const span = range[1] - range[0];
                setRange(fitTimeline(bounds, time - span / 2n, span));
            }
            showRows();
        },
    };
}

// The browser uses these functions directly from the classic script.
if (typeof module !== "undefined") {
    module.exports = { timelineScale, fitTimeline, zoomTimeline, durationLabel };
}
