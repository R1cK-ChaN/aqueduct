// Project validated session rows into the order table and local-time timeline.
function sessionModel(parser, tools) {
  const { fixed, formatFixed } = tools;
  const counts = { actions: {}, reports: {}, rejections: {}, gaps: {}, timers: {} };
  const byId = new Map();
  const times = [];
  const timeline = [];
  const series = { bid: [], ask: [], position: [], cash: [] };
  const marks = [];
  let bounds = null;
  let timelineNeedsSort = false;
  let orderCache = null;
  let nextFill = 0;

  function count(group, key) {
    group[key] = (group[key] ?? 0) + 1;
  }

  function compare(a, b) {
    if (a === b) return 0;
    if (a === null) return 1;
    if (b === null) return -1;
    return a < b ? -1 : 1;
  }

  // One heap entry per price level. Empty levels are removed when they reach
  // the top, so each update costs at most O(log levels) amortized.
  function priceBook(better) {
    const heap = [];
    const levels = new Map();
    function change(price, delta) {
      if (levels.has(price)) {
        levels.set(price, levels.get(price) + delta);
        return;
      }
      levels.set(price, delta);
      let i = heap.length;
      heap.push(price);
      while (i > 0) {
        const parent = Math.floor((i - 1) / 2);
        if (!better(price, heap[parent])) break;
        heap[i] = heap[parent];
        i = parent;
      }
      heap[i] = price;
    }
    function best() {
      while (heap.length && levels.get(heap[0]) === 0) {
        levels.delete(heap[0]);
        const last = heap.pop();
        if (heap.length === 0) break;
        let i = 0;
        while (2 * i + 1 < heap.length) {
          let child = 2 * i + 1;
          if (child + 1 < heap.length && better(heap[child + 1], heap[child])) child++;
          if (!better(heap[child], last)) break;
          heap[i] = heap[child];
          i = child;
        }
        heap[i] = last;
      }
      return heap[0] ?? null;
    }
    return { change, best };
  }

  const books = { buy: priceBook((a, b) => a > b), sell: priceBook((a, b) => a < b) };

  function step(points, time, value, initial) {
    const previous = points.length ? points[points.length - 1].value : initial;
    if (previous !== value) points.push({ time, value });
  }

  function priority(index) {
    const row = parser.rows[index];
    if (row.kind === "report") {
      return row.variant === "filled" || row.variant.endsWith("rejected") ? 4 : 3;
    }
    if (row.kind === "action") return 2;
    return row.kind === "start" || row.kind === "end" ? 0 : 1;
  }

  function indexTime(row, index) {
    const stamp = row.ts_local_ns ?? row.cutoff_ns ?? row.minute_start_ns
      ?? row.stop_ns ?? row.process_start_wall_ns;
    const time = stamp == null ? null : BigInt(stamp);
    times[index] = time;
    if (time === null) return;
    if (!bounds) bounds = [time, time];
    if (time < bounds[0]) bounds[0] = time;
    if (time > bounds[1]) bounds[1] = time;

    const last = timeline.at(-1);
    if (last !== undefined && times[last] === time) {
      if (priority(index) > priority(last)) timeline[timeline.length - 1] = index;
    } else {
      if (last !== undefined && times[last] > time) timelineNeedsSort = true;
      timeline.push(index);
    }
  }

  // Checkpoint and diagnostic rows can describe times before their file
  // position. Keep file order for the table, time order for hit testing.
  function nearest(time) {
    if (!timeline.length) return parser.rows.length ? 0 : null;
    if (timelineNeedsSort) {
      timeline.sort((a, b) => compare(times[a], times[b]) || priority(b) - priority(a));
      let size = 0;
      for (const index of timeline) {
        if (size === 0 || times[timeline[size - 1]] !== times[index]) timeline[size++] = index;
      }
      timeline.length = size;
      timelineNeedsSort = false;
    }
    const i = lowerBound(timeline, time, index => times[index]);
    if (i === 0) return timeline[0];
    if (i === timeline.length) return timeline[i - 1];
    return time - times[timeline[i - 1]] < times[timeline[i]] - time ? timeline[i - 1] : timeline[i];
  }

  function rowTime(index) {
    // A backtest start has no clock. Pin its table selection to the first event.
    if (index === 0 && times[0] === null) return bounds?.[0] ?? null;
    return times[index] ?? null;
  }

  function getOrder(row, index) {
    let order = byId.get(row.cloid);
    if (!order) {
      order = {
        cloid: row.cloid, side: null, state: "unknown", price: null, remaining: null,
        filled: 0n, resting: false, firstIndex: index, lastIndex: index,
        events: [], requests: { place: 0, modify: 0 },
      };
      byId.set(row.cloid, order);
    }
    order.events.push(index);
    order.lastIndex = index;
    return order;
  }

  // Associate replies with submissions in order, including overlapping
  // modifications and duplicate placements carrying a different price.
  function nextRequest(order, variant) {
    while (order.requests[variant] < order.events.length) {
      const row = parser.rows[order.events[order.requests[variant]++]];
      if (row.kind === "action" && row.variant === variant) return row;
    }
    return null;
  }

  function setTerms(order, row) {
    order.price = fixed(row.px);
    order.remaining = fixed(row.qty);
    if (row.side) order.side = row.side;
  }

  function applyReport(order, row, index) {
    const time = times[index];
    const previousSide = order.side;
    const previousPrice = order.resting ? order.price : null;
    if (row.variant.endsWith("rejected")) {
      let request;
      if (row.variant === "rejected") request = nextRequest(order, "place");
      if (row.variant === "modify_rejected") request = nextRequest(order, "modify");
      count(counts.rejections, row.reason);
      marks.push({
        type: "rejection", time, index, count: 1, side: request?.side ?? order.side,
        price: request ? fixed(request.px) : order.price,
      });
      if (row.variant === "rejected" &&
          (row.reason !== "duplicate_client_order_id" || order.state === "placed" || order.state === "unknown")) {
        order.state = "rejected";
        order.remaining = 0n;
        order.resting = false;
      }
    } else if (row.variant === "accepted") {
      const placed = nextRequest(order, "place");
      if (placed && order.state !== "filled") {
        setTerms(order, placed);
        order.remaining -= order.filled;
      }
      if (order.filled > 0n) {
        order.state = order.remaining !== null && order.remaining <= 0n ? "filled" : "partially filled";
      } else {
        order.state = "accepted";
      }
      order.resting = order.side !== null && order.remaining !== null && order.remaining > 0n;
    } else if (row.variant === "modified") {
      nextRequest(order, "modify");
      setTerms(order, row);
      order.state = order.filled > 0n ? "partially filled" : "modified";
      order.resting = order.side !== null && order.remaining > 0n;
    } else if (row.variant === "canceled") {
      order.state = "canceled";
      order.remaining = 0n;
      order.resting = false;
    } else if (row.variant === "filled") {
      const qty = fixed(row.qty);
      order.side = row.side;
      order.filled += qty;
      if (order.remaining === null) {
        order.state = "fill reported";
      } else {
        order.remaining -= qty;
        order.state = order.remaining > 0n ? "partially filled" : "filled";
        if (order.remaining <= 0n) order.resting = false;
      }
      marks.push({ type: "fill", time, index, count: 1, side: row.side, price: fixed(row.px) });
      const fill = parser.fills[nextFill++];
      step(series.position, time, fill.position, 0n);
      step(series.cash, time, fill.cash, 0n);
    }
    const price = order.resting ? order.price : null;
    if (price !== previousPrice || order.side !== previousSide) {
      if (previousPrice !== null) books[previousSide].change(previousPrice, -1);
      if (price !== null) books[order.side].change(price, 1);
      step(series.bid, time, books.buy.best(), null);
      step(series.ask, time, books.sell.best(), null);
    }
  }

  function add(index) {
    const row = parser.rows[index];
    indexTime(row, index);
    if (row.kind === "gap") count(counts.gaps, row.cause);
    if (row.kind === "timer_set" || row.kind === "timer_fired") count(counts.timers, row.kind);
    if (row.kind !== "action" && row.kind !== "report") return;
    count(row.kind === "action" ? counts.actions : counts.reports, row.variant);
    if (!row.cloid) return; // cancel_all has no individual order until reports arrive.
    orderCache = null;
    const order = getOrder(row, index);
    if (row.kind === "report") {
      applyReport(order, row, index);
    } else if (row.variant === "place" && order.state === "unknown") {
      setTerms(order, row);
      order.state = "placed";
    }
  }

  function summary() {
    const states = new Set();
    for (const order of byId.values()) states.add(order.state);
    return { counts, states: [...states].sort(), orderCount: byId.size, bounds };
  }

  function describeEvent(index) {
    const row = parser.rows[index];
    const label = row.kind === "action"
      ? { place: "placed", modify: "modify requested", cancel: "cancel requested" }[row.variant]
      : row.variant.replaceAll("_", " ");
    return row.reason ? `${label} (${row.reason})` : label;
  }

  function describeOrder(order) {
    const { cloid, side, state, price, remaining, filled, firstIndex, lastIndex, events } = order;
    const eventCount = events.length;
    const life = eventCount <= 12 ? events.map(describeEvent) : [
      ...events.slice(0, 5).map(describeEvent), `… ${eventCount - 10} more …`,
      ...events.slice(-5).map(describeEvent),
    ];
    return {
      cloid, side: side ?? "—", state, price: price === null ? "—" : formatFixed(price),
      remaining: remaining === null ? "—" : formatFixed(remaining), filled: formatFixed(filled),
      life: life.join(" → "), firstIndex, lastIndex, eventCount,
    };
  }

  function orders({ state = "", sort = "cloid", descending = false, offset = 0, limit = 50 } = {}) {
    if (!orderCache || orderCache.state !== state || orderCache.sort !== sort || orderCache.descending !== descending) {
      const list = [...byId.values()].filter(order => !state || order.state === state);
      const get = sort === "eventCount" ? order => order.events.length : order => order[sort];
      list.sort((a, b) => {
        const result = compare(get(a), get(b));
        return (descending ? -result : result) || compare(a.cloid, b.cloid);
      });
      orderCache = { state, sort, descending, list };
    }
    const { list } = orderCache;
    return { total: list.length, items: list.slice(offset, offset + limit).map(describeOrder) };
  }

  function lowerBound(list, time, getTime) {
    let lo = 0;
    let hi = list.length;
    while (lo < hi) {
      const mid = Math.floor((lo + hi) / 2);
      if (getTime(list[mid]) < time) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  function chart(from, to, width) {
    const pixels = BigInt(Math.max(1, Math.round(width)));
    const span = to - from || 1n;
    const column = time => ((time - from) * (pixels - 1n)) / span;
    const getTime = point => point.time;

    function steps(points, initial) {
      const start = lowerBound(points, from, getTime);
      const stop = lowerBound(points, to + 1n, getTime);
      const result = [{ time: from, value: start > 0 ? points[start - 1].value : initial }];
      if (stop - start <= width * 4) return result.concat(points.slice(start, stop));
      // Keep both ends, extrema, and a break in the quote for each pixel.
      for (let first = start; first < stop;) {
        const x = column(points[first].time);
        let low = -1, high = -1, gap = -1;
        let end = first;
        while (end < stop && column(points[end].time) === x) {
          const value = points[end].value;
          if (value === null) {
            if (gap === -1) gap = end;
          } else {
            if (low === -1 || value < points[low].value) low = end;
            if (high === -1 || value > points[high].value) high = end;
          }
          end++;
        }
        const indices = [...new Set([first, low, high, gap, end - 1])].sort((a, b) => a - b);
        for (const i of indices) if (i >= 0) result.push(points[i]);
        first = end;
      }
      return result;
    }

    function visibleMarks() {
      const start = lowerBound(marks, from, getTime);
      const stop = lowerBound(marks, to + 1n, getTime);
      if (stop - start <= width * 4) return marks.slice(start, stop);
      const result = [];
      for (let first = start; first < stop;) {
        const x = column(marks[first].time);
        const groups = new Map();
        let end = first;
        while (end < stop && column(marks[end].time) === x) {
          const mark = marks[end++];
          const key = [mark.type, mark.side, mark.price === null].join(",");
          const group = groups.get(key);
          if (!group) {
            groups.set(key, { pivot: mark.price, low: mark, high: mark, below: 0, total: 1 });
          } else {
            if (mark.price < group.low.price) group.low = mark;
            if (mark.price > group.high.price) group.high = mark;
            if (mark.price < group.pivot) group.below++;
            group.total++;
          }
        }
        for (const { low, high, below, total } of groups.values()) {
          const lowCount = low === high ? 0 : Math.max(1, below);
          if (lowCount) result.push({ ...low, count: lowCount });
          result.push({ ...high, count: total - lowCount });
        }
        first = end;
      }
      return result;
    }
    return {
      bid: steps(series.bid, null), ask: steps(series.ask, null),
      position: steps(series.position, 0n), cash: steps(series.cash, 0n), marks: visibleMarks(),
    };
  }

  return { add, summary, orders, rowTime, nearest, chart };
}

globalThis.sessionModel = sessionModel;
