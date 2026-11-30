(() => {
  const byId = id => document.getElementById(id);
  const { formatFixed } = sessionTools();
  const count = new Intl.NumberFormat("en");
  const pending = new Map();
  let worker = null;
  let nextId = 0;
  let sampleRead = null;
  let summary = null;

  function describe(row) {
    switch (row.kind) {
      case "start": return [row.coin, row.driver, row.strategy_name].join(" · ");
      case "end": return "Recorded final position " + row.pnl.position + ", cash " + row.pnl.cash + " USD";
      case "gap": return row.cause + " · raw record " + row.raw.record_index;
      case "timer_set": return "Timer " + row.timer_id + " due at " + row.deadline_ns + " ns";
      case "timer_fired": return "Timer " + row.timer_id;
      case "diagnostic": return row.callbacks + " market callbacks";
      case "checkpoint": return "Through sequence " + (row.last_seq ?? "—");
    }
    if (row.variant === "filled") {
      return row.side + " " + row.qty + " at " + row.px + " · " + row.liquidity + " fee " + row.fee + " USD";
    }
    if (row.qty !== undefined) return [row.side, row.qty, "at", row.px, row.tif].filter(Boolean).join(" ");
    if (row.reason) return row.reason + " · " + row.cloid;
    return row.cloid ?? (row.instrument === null ? "All instruments" : "Instrument " + row.instrument);
  }

  function showError(message) {
    byId("error").textContent = message;
    byId("error").hidden = !message;
  }

  function request(type, args) {
    if (!worker) return Promise.resolve(null);
    const id = ++nextId;
    return new Promise(resolve => {
      pending.set(id, resolve);
      worker.postMessage({ type, id, ...args });
    });
  }

  const timeline = createTimeline(byId("timeline"), {
    requestChart: (from, to, width) => request("chart", { from, to, width }),
    nearest: (time, preferredIndex) => request("nearest", { time, preferredIndex }),
    selectRow: index => rowTable.select(index),
    describe,
  });
  const rowTable = createRowTable(request, item => {
    if (!item) {
      timeline.select(null, null);
      byId("row-detail").hidden = true;
      return;
    }
    timeline.select(item.index, item.time, item.row);
    byId("detail-title").textContent = "Line " + count.format(item.index + 1) + " · " +
      [item.row.kind, item.row.variant].filter(Boolean).join(" / ");
    byId("row-json").textContent = JSON.stringify(item.row, null, 2);
    const balance = item.balance;
    byId("fill-balance").textContent = balance
      ? "After this fill, position is " + formatFixed(balance.position) + ", trading cash " +
        formatFixed(balance.cash) + " USD, fees " + formatFixed(balance.fees) + " USD, traded notional " +
        formatFixed(balance.notional) + " USD."
      : "";
    byId("row-detail").hidden = false;
  }, describe);
  const orderTable = createOrderTable(request, (cloid, index) => rowTable.showOrder(cloid, index));

  function element(tag, value) {
    const node = document.createElement(tag);
    node.textContent = value;
    return node;
  }

  function fields(id, row) {
    const list = byId(id);
    list.replaceChildren();
    for (const [key, value] of Object.entries(row)) {
      const displayed = value !== null && typeof value === "object" ? JSON.stringify(value, null, 2) : String(value);
      list.append(element("dt", key), element("dd", displayed));
    }
  }
  // Manifests may be long. Format them only when the reader opens their row.
  for (const [id, key] of [["start-fields", "start"], ["end-fields", "end"]]) {
    const details = byId(id).closest("details");
    details.addEventListener("toggle", () => {
      if (details.open && !byId(id).childElementCount && summary?.[key]) fields(id, summary[key]);
    });
  }

  function overview(data) {
    const { start, end, totals } = data;
    byId("seal").textContent = end ? (data.error ? "End row in valid prefix" : "Sealed") : "Not sealed";
    byId("identity").textContent = [start.coin, start.strategy_name, start.driver, start.network].join(" · ");
    const balances = byId("balances");
    balances.replaceChildren();
    for (const [key, name] of [
      ["position", "Position (" + start.coin + ")"], ["cash", "Trading cash (USD, before fees)"],
      ["fees", "Fees (USD)"], ["notional", "Traded notional (USD)"],
    ]) {
      const metric = document.createElement("div");
      metric.append(element("dt", name), element("dd", formatFixed(totals[key])));
      balances.append(metric);
    }
    byId("recorded").hidden = !end;
    const groups = byId("counts");
    groups.replaceChildren();
    for (const [key, name] of [
      ["actions", "Actions"], ["reports", "Reports"], ["rejections", "Rejections by reason"],
      ["gaps", "Gaps"], ["timers", "Timers"],
    ]) {
      const group = document.createElement("div");
      const entries = Object.entries(data.counts[key]).sort(([a], [b]) => a.localeCompare(b));
      const total = entries.reduce((sum, [, n]) => sum + n, 0);
      group.append(element("h3", name + " (" + count.format(total) + ")"));
      const list = document.createElement("dl");
      for (const [label, n] of entries) list.append(element("dt", label), element("dd", count.format(n)));
      group.append(list);
      groups.append(group);
    }
  }

  function closeFile() {
    worker?.terminate();
    worker = null;
    for (const resolve of pending.values()) resolve(null);
    pending.clear();
  }

  async function openFile(file) {
    sampleRead?.abort();
    sampleRead = null;
    closeFile();
    summary = null;
    timeline.reset();
    orderTable.reset();
    rowTable.reset();
    for (const id of ["run", "nav", "row-detail"]) byId(id).hidden = true;
    for (const details of document.querySelectorAll("#overview details")) details.open = false;
    for (const id of ["start-fields", "end-fields", "row-json"]) byId(id).replaceChildren();
    showError("");
    const status = byId("status");
    status.textContent = "Reading " + file.name + "…";
    const progress = byId("progress");
    progress.max = Math.max(1, file.size);
    progress.value = 0;
    progress.hidden = false;
    try {
      worker = createSessionWorker();
      const current = worker;
      current.onmessage = ({ data }) => {
        if (worker !== current) return;
        if (data.type === "progress") {
          progress.value = data.bytes;
          status.textContent = "Reading " + file.name + " · " + count.format(data.rows) + " rows";
          return;
        }
        if (data.error) showError(data.error);
        pending.get(data.id)?.(data.result ?? null);
        pending.delete(data.id);
      };
      current.onerror = event => {
        if (worker !== current) return;
        closeFile();
        progress.hidden = true;
        status.textContent = "";
        showError(event.message || "The session reader stopped.");
      };
      const data = await request("load", { file });
      if (worker !== current) return;
      progress.hidden = true;
      if (!data) {
        closeFile();
        status.textContent = "";
        return;
      }
      summary = data;
      status.textContent = file.name + " · " + count.format(data.rowCount) +
        (data.rowCount === 1 ? " row read" : " rows read");
      if (data.error) showError("Line " + count.format(data.error.line) + " — " + data.error.message);
      if (!data.start) return;
      overview(data);
      byId("run").hidden = false;
      byId("nav").hidden = false;
      rowTable.setSession(data.kinds, data.rowCount);
      orderTable.setSession(data.states);
      timeline.setSession(data);
    } catch (error) {
      closeFile();
      progress.hidden = true;
      status.textContent = "";
      showError(error.message);
    }
  }

  byId("file").addEventListener("change", event => {
    const [file] = event.target.files;
    event.target.value = "";
    if (file) openFile(file);
  });
  // Prevent the browser from navigating away when the file lands outside the picker.
  document.addEventListener("dragover", event => {
    if (!event.dataTransfer.types.includes("Files")) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
    byId("drop-zone").classList.add("dragging");
  });
  document.addEventListener("dragleave", event => {
    if (!event.relatedTarget) byId("drop-zone").classList.remove("dragging");
  });
  document.addEventListener("drop", event => {
    event.preventDefault();
    byId("drop-zone").classList.remove("dragging");
    const [file] = event.dataTransfer.files;
    if (file) openFile(file);
  });
  byId("sample").addEventListener("click", async () => {
    sampleRead?.abort();
    const controller = new AbortController();
    sampleRead = controller;
    try {
      const response = await fetch("sample-session.jsonl", {
        signal: controller.signal, credentials: "omit", redirect: "error",
      });
      if (!response.ok) throw new Error("Sample read failed.");
      const blob = await response.blob();
      if (sampleRead === controller) openFile(new File([blob], "sample-session.jsonl"));
    } catch {
      if (sampleRead === controller) {
        showError("Could not read the sample. Choose sample-session.jsonl with the file picker, or serve the viewer from a local web server.");
      }
    }
  });
})();
