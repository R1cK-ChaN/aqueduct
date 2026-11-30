function sessionWorker(makeTools, makeModel, readLines) {
  const tools = makeTools();
  const parser = tools.createParser();
  const model = makeModel(parser, tools);
  const rows = parser.rows;
  const kinds = new Map();
  const rowLimit = 1_000_000;
  let lastFilter = null;
  let matches = null;

  async function load(file) {
    let readError = null;
    let lastProgress = 0;
    try {
      await readLines(file, line => {
        const index = rows.length;
        if (index >= rowLimit) {
          readError = { line: index + 1, message: "Stopped at the 1,000,000-row limit." };
          return false;
        }
        if (!parser.pushLine(line)) return false;
        const { kind, variant } = rows[index];
        if (!kinds.has(kind)) kinds.set(kind, new Set());
        if (variant) kinds.get(kind).add(variant);
        model.add(index);
        return true;
      }, bytes => {
        const now = performance.now();
        if (now - lastProgress >= 80 || bytes === file.size) {
          self.postMessage({ type: "progress", bytes, rows: rows.length });
          lastProgress = now;
        }
      });
    } catch (error) {
      readError = { line: rows.length + 1, message: error.message };
    }
    parser.finish();
    return {
      ...model.summary(),
      rowCount: rows.length,
      start: parser.start,
      end: parser.end,
      error: readError ?? parser.error,
      totals: parser.totals,
      kinds: Object.fromEntries(Array.from(kinds, ([kind, variants]) => [kind, [...variants]])),
    };
  }

  // Keep one filtered index. With no filters the physical row index is sufficient.
  function filterRows({ kind, variant, cloid }) {
    const key = JSON.stringify([kind, variant, cloid]);
    if (key !== lastFilter) {
      lastFilter = key;
      matches = null;
      if (kind || variant || cloid) {
        matches = [];
        rows.forEach((row, index) => {
          if ((!kind || row.kind === kind) && (!variant || row.variant === variant)
              && (!cloid || row.cloid === cloid)) matches.push(index);
        });
      }
    }
    return matches;
  }

  function entry(index) {
    if (!rows[index]) return null;
    return { index, time: model.rowTime(index), row: rows[index] };
  }

  function locate(sorted, value, key) {
    let low = 0;
    let high = sorted.length;
    while (low < high) {
      const mid = Math.floor((low + high) / 2);
      if (key(sorted[mid]) < value) low = mid + 1;
      else high = mid;
    }
    return low < sorted.length && key(sorted[low]) === value ? low : -1;
  }

  const queries = {
    chart: args => model.chart(args.from, args.to, args.width),
    nearest: args => entry(args.preferredIndex ?? model.nearest(args.time)),
    orders: args => model.orders(args),
    rows(args) {
      const filtered = filterRows(args);
      const total = filtered ? filtered.length : rows.length;
      const items = [];
      for (let pos = args.offset; pos < Math.min(total, args.offset + args.limit); pos++) {
        items.push(entry(filtered ? filtered[pos] : pos));
      }
      return { items, total };
    },
    select(args) {
      const filtered = filterRows(args);
      const item = entry(args.index);
      if (!item) return null;
      item.offset = filtered ? locate(filtered, item.index, index => index) : item.index;
      if (item.row.variant === "filled") {
        const pos = locate(parser.fills, item.index, fill => fill.index);
        item.balance = parser.fills[pos];
      }
      return item;
    },
  };

  self.onmessage = async ({ data }) => {
    try {
      const result = data.type === "load" ? await load(data.file) : queries[data.type](data);
      self.postMessage({ id: data.id, result });
    } catch (error) {
      self.postMessage({ id: data.id, error: error.message });
    }
  };
}

// Local pages cannot import modules or worker scripts across opaque file origins.
// Only these bundled functions supply source code. Session bytes arrive as a File message.
function createSessionWorker() {
  const script = `(${sessionWorker})(${sessionTools}, ${sessionModel}, ${readSessionLines});`;
  const url = URL.createObjectURL(new Blob([script], { type: "text/javascript" }));
  try {
    return new Worker(url);
  } finally {
    URL.revokeObjectURL(url);
  }
}
