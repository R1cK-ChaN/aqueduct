function tableOptions(select, all, values) {
  select.replaceChildren(new Option(all, ""), ...values.map(value => new Option(value, value)));
}

function createOrderTable(request, showOrder) {
  const state = document.getElementById("order-state");
  const body = document.getElementById("order-body");
  const caption = document.getElementById("order-count");
  const prev = document.getElementById("order-prev");
  const next = document.getElementById("order-next");
  const headers = document.querySelectorAll("#orders button[data-sort]");
  const limit = 20;
  let active = false, version = 0, offset = 0, sort = "cloid", descending = false;

  async function render() {
    if (!active) return;
    const ticket = ++version;
    prev.disabled = next.disabled = true;
    const page = await request("orders", { state: state.value, sort, descending, offset, limit });
    if (ticket !== version || !page) return;
    const fragment = document.createDocumentFragment();
    for (const order of page.items) {
      const tr = document.createElement("tr");
      const id = document.createElement("button");
      id.type = "button";
      id.className = "order-id";
      id.textContent = order.cloid;
      id.addEventListener("click", () => showOrder(order.cloid, order.firstIndex));
      tr.insertCell().append(id);
      for (const name of ["side", "state", "price", "remaining", "filled", "life"]) {
        tr.insertCell().textContent = order[name];
      }
      fragment.append(tr);
    }
    body.replaceChildren(fragment);
    prev.disabled = offset === 0;
    next.disabled = offset + limit >= page.total;
    caption.textContent = page.total
      ? `Orders ${offset + 1}–${offset + page.items.length} of ${page.total.toLocaleString("en-US")}`
      : "No matching orders.";
    for (const button of headers) {
      if (button.dataset.sort === sort) {
        button.parentElement.setAttribute("aria-sort", descending ? "descending" : "ascending");
      } else {
        button.parentElement.removeAttribute("aria-sort");
      }
    }
  }

  state.addEventListener("change", () => { offset = 0; render(); });
  prev.addEventListener("click", () => { offset = Math.max(0, offset - limit); render(); });
  next.addEventListener("click", () => { offset += limit; render(); });
  for (const button of headers) {
    button.addEventListener("click", () => {
      descending = button.dataset.sort === sort && !descending;
      sort = button.dataset.sort;
      offset = 0;
      render();
    });
  }

  function reset() {
    active = false;
    version++;
    offset = 0;
    sort = "cloid";
    descending = false;
    body.replaceChildren();
    caption.textContent = "";
    prev.disabled = next.disabled = true;
    tableOptions(state, "All states", []);
    for (const button of headers) button.parentElement.removeAttribute("aria-sort");
  }

  function setSession(states) {
    reset();
    active = true;
    tableOptions(state, "All states", states);
    return render();
  }
  return { setSession, reset };
}

function createRowTable(request, onSelect, describe) {
  const grid = document.getElementById("row-grid");
  const header = document.getElementById("row-header");
  const space = document.getElementById("row-space");
  const windowRows = document.getElementById("row-window");
  const count = document.getElementById("row-count");
  const kind = document.getElementById("kind");
  const variant = document.getElementById("variant");
  const orderFilter = document.getElementById("order-filter");
  const rowHeight = 32;
  const maxHeight = 6_000_000;
  const overscan = 4;
  let active = false, kinds = {}, fileRows = 0, total = 0, cloid = "";
  let viewVersion = 0, selectionVersion = 0, frame = 0, page = null;
  let selectedIndex = null, selectedOffset = null, chooseFirst = false;

  function filters() {
    return { kind: kind.value, variant: variant.value, cloid };
  }

  function updateVariants() {
    const values = kind.value ? kinds[kind.value] : Object.values(kinds).flat();
    tableOptions(variant, "All variants", [...new Set(values)].sort());
  }

  function setTotal(size) {
    total = size;
    space.style.height = Math.min(size * rowHeight, maxHeight) + "px";
    grid.setAttribute("aria-rowcount", String(size + 1));
    const n = size.toLocaleString("en-US");
    count.textContent = size === fileRows ? `${n} ${size === 1 ? "row" : "rows"}`
      : `${n} of ${fileRows.toLocaleString("en-US")} rows`;
  }

  // At large row counts, map the logical extent into a native scrollbar
  // shorter than the browser's layout height limit. Rows stay 32px tall.
  function viewport() {
    const height = Math.max(rowHeight, grid.clientHeight - header.offsetHeight);
    const logicalRange = Math.max(0, total * rowHeight - height);
    const scrollRange = Math.max(0, Math.min(total * rowHeight, maxHeight) - height);
    const scroll = Math.min(Math.max(0, grid.scrollTop), scrollRange);
    const top = scrollRange ? scroll / scrollRange * logicalRange : 0;
    return { height, logicalRange, scrollRange, scroll, top };
  }

  function highlight() {
    grid.removeAttribute("aria-activedescendant");
    for (const row of windowRows.children) {
      const current = Number(row.dataset.index) === selectedIndex;
      row.setAttribute("aria-selected", String(current));
      if (current) grid.setAttribute("aria-activedescendant", row.id);
    }
  }

  function paint(items, offset) {
    const fragment = document.createDocumentFragment();
    for (const [i, item] of items.entries()) {
      const { index, row } = item;
      const element = document.createElement("div");
      element.className = "row-columns";
      element.id = `session-row-${index}`;
      element.dataset.index = String(index);
      element.setAttribute("role", "row");
      element.setAttribute("aria-rowindex", String(offset + i + 2));
      const time = row.ts_local_ns ?? row.stop_ns ?? row.cutoff_ns ?? row.minute_start_ns
        ?? row.process_start_wall_ns ?? "—";
      for (const text of [index + 1, row.kind, row.variant ?? "—", time, describe(row)]) {
        const cell = document.createElement("span");
        cell.setAttribute("role", "gridcell");
        cell.textContent = text;
        element.append(cell);
      }
      fragment.append(element);
    }
    windowRows.replaceChildren(fragment);
    highlight();
  }

  async function render() {
    if (!active) return;
    const ticket = ++viewVersion;
    const { height, scroll, top } = viewport();
    const offset = Math.max(0, Math.floor(top / rowHeight) - overscan);
    const limit = Math.ceil(height / rowHeight) + overscan * 2 + 1;
    const windowTop = Math.max(0, scroll + offset * rowHeight - top);
    if (page && page.offset === offset && page.limit === limit) {
      windowRows.style.top = windowTop + "px";
      return;
    }
    const result = await request("rows", { ...filters(), offset, limit });
    if (ticket !== viewVersion || !result) return;
    if (result.total !== total) setTotal(result.total);
    page = { offset, limit, items: result.items };
    windowRows.style.top = windowTop + "px";
    paint(page.items, offset);
    if (chooseFirst) {
      chooseFirst = false;
      if (page.items.length) select(page.items[0].index);
    }
  }

  function scheduleRender() {
    if (!active || frame) return;
    frame = requestAnimationFrame(() => { frame = 0; render(); });
  }

  function clearWindow(first) {
    viewVersion++;
    selectionVersion++;
    selectedIndex = selectedOffset = page = null;
    chooseFirst = first;
    grid.scrollTop = 0;
    windowRows.replaceChildren();
    grid.removeAttribute("aria-activedescendant");
  }

  function filterOrder(id) {
    cloid = id;
    orderFilter.hidden = !id;
    orderFilter.querySelector("span").textContent = id ? `Client order ID ${id}` : "";
  }

  function reveal(offset) {
    const { height, logicalRange, scrollRange, top } = viewport();
    if (!logicalRange) return;
    const rowTop = offset * rowHeight;
    const rowBottom = rowTop + rowHeight;
    if (rowTop < top) grid.scrollTop = rowTop / logicalRange * scrollRange;
    else if (rowBottom > top + height) grid.scrollTop = (rowBottom - height) / logicalRange * scrollRange;
  }

  async function select(index) {
    if (!active) return;
    const ticket = ++selectionVersion;
    chooseFirst = false;
    const item = await request("select", { ...filters(), index });
    if (ticket !== selectionVersion || !item) return;
    if (item.offset < 0) {
      kind.value = "";
      updateVariants();
      filterOrder("");
      clearWindow(false);
      setTotal(fileRows);
      item.offset = index;
    }
    selectedIndex = index;
    selectedOffset = item.offset;
    reveal(selectedOffset);
    highlight();
    scheduleRender();
    onSelect(item);
  }

  async function selectOffset(offset) {
    selectedOffset = offset;
    const cached = page?.items[offset - page.offset];
    if (cached) return select(cached.index);
    const ticket = ++selectionVersion;
    const result = await request("rows", { ...filters(), offset, limit: 1 });
    if (ticket === selectionVersion && result?.items.length) return select(result.items[0].index);
  }

  function reset() {
    active = false;
    kinds = {};
    fileRows = 0;
    filterOrder("");
    clearWindow(false);
    setTotal(0);
    tableOptions(kind, "All kinds", []);
    updateVariants();
  }

  function setSession(variantsByKind, rowCount) {
    reset();
    active = true;
    kinds = variantsByKind;
    fileRows = rowCount;
    setTotal(rowCount);
    tableOptions(kind, "All kinds", Object.keys(kinds).sort());
    updateVariants();
    return render();
  }

  function showOrder(id, index) {
    kind.value = "";
    updateVariants();
    filterOrder(id);
    clearWindow(false);
    render();
    grid.focus();
    return select(index);
  }

  function changeFilter() {
    clearWindow(true);
    onSelect(null);
    render();
  }
  kind.addEventListener("change", () => { updateVariants(); changeFilter(); });
  variant.addEventListener("change", changeFilter);
  orderFilter.querySelector("button").addEventListener("click", () => { filterOrder(""); changeFilter(); grid.focus(); });
  grid.addEventListener("scroll", scheduleRender);
  new ResizeObserver(scheduleRender).observe(grid);
  windowRows.addEventListener("click", event => {
    const row = event.target.closest("[data-index]");
    if (row) { grid.focus({ preventScroll: true }); select(Number(row.dataset.index)); }
  });
  grid.addEventListener("keydown", event => {
    if (!active || !total) return;
    const { top, height } = viewport();
    const first = Math.floor(top / rowHeight);
    const pageSize = Math.max(1, Math.floor(height / rowHeight));
    let offset;
    switch (event.key) {
      case "ArrowDown": offset = selectedOffset === null ? first : selectedOffset + 1; break;
      case "ArrowUp": offset = selectedOffset === null ? first : selectedOffset - 1; break;
      case "PageDown": offset = (selectedOffset ?? first) + pageSize; break;
      case "PageUp": offset = (selectedOffset ?? first) - pageSize; break;
      case "Home": offset = 0; break;
      case "End": offset = total - 1; break;
      default: return;
    }
    event.preventDefault();
    selectOffset(Math.max(0, Math.min(total - 1, offset)));
  });

  return { setSession, select, showOrder, reset };
}
