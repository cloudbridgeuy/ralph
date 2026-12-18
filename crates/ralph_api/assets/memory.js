function sidebarRows(threads, current) {
  const missing = current !== "main" && !threads.some((thread) => thread.name === current);
  const counts = new Map();
  for (const thread of threads) {
    const label = thread.label ?? thread.name;
    counts.set(label, (counts.get(label) || 0) + 1);
  }
  if (missing) counts.set(current, (counts.get(current) || 0) + 1);
  const rows = threads.map((thread) => {
    const label = thread.label ?? thread.name;
    return { ...thread, label: counts.get(label) > 1 ? label + " (" + thread.name + ")" : label };
  });
  const active = rows.filter((thread) => !thread.merged);
  const merged = rows.filter((thread) => thread.merged);
  if (missing) active.push({ name: current, label: current, parked: false, merged: false });
  return { active, merged, open: merged.some((thread) => thread.name === current) };
}

function threadLink(name, current, note, label = name) {
  const attrs = { href: buildHash({ thread: name }), ...(name === current ? { "aria-current": "page" } : {}) };
  const link = el("a", label, attrs);
  if (note) append(link, pill(note, "parked"));
  return link;
}

function threadList(threads, current) {
  const list = el("ul");
  for (const thread of threads) {
    const note = thread.parked && !thread.merged ? "P" : "";
    append(list, append(el("li"), threadLink(thread.name, current, note, thread.label)));
  }
  return list;
}

function threadSidebar(rows, current) {
  const { active, merged, open } = rows;
  const nav = el("nav", null, { class: "thread-rail", "aria-label": "Threads" });
  const root = append(el("li"), threadLink("main", current));
  if (active.length) append(root, threadList(active, current));
  if (merged.length) {
    const disclosure = el("details");
    disclosure.open = open;
    append(disclosure, el("summary", "Merged (" + merged.length + ")"), threadList(merged, current));
    append(root, disclosure);
  }
  return append(nav, append(el("ul"), root));
}

let messageDialog = null;

function closeMemoryMessage() {
  if (!messageDialog) return false;
  messageDialog.close();
  messageDialog.remove();
  messageDialog = null;
  return true;
}

function tabWrapIndex(key, reverse, at, count) {
  if (key !== "Tab" || count === 0) return null;
  if (reverse && at === 0) return count - 1;
  if (!reverse && at === count - 1) return 0;
  return null;
}

function onMessageKey(event) {
  if (event.key !== "Tab") return;
  const stops = Array.from(event.currentTarget.querySelectorAll('button:not(:disabled), a[href], [tabindex="0"]'));
  const next = tabWrapIndex(event.key, event.shiftKey, stops.indexOf(document.activeElement), stops.length);
  if (next === null) return;
  event.preventDefault();
  stops[next].focus();
}

function openMemoryMessage(entry, trigger) {
  closeMemoryMessage();
  const main = document.getElementById("main");
  const mine = generation;
  const hash = location.hash;
  const title = el("h2", "Message #" + entry.i, { id: "memory-message-title" });
  const dialog = el("dialog", null, { class: "memory-message", "aria-labelledby": title.id });
  const close = el("button", "Close", { type: "button", class: "btn", autofocus: "" });
  const head = append(el("header"), title, el("span", entry.role, roleAttrs(entry.role)),
    el("time", entry.at, { datetime: entry.at }), close);
  const body = el("div", null, { class: "message-body", tabindex: "0" });
  append(main, append(dialog, head, body));
  messageDialog = dialog;
  const currentView = () => generation === mine && location.hash === hash;
  close.addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    if (messageDialog !== dialog) return;
    messageDialog = null;
    dialog.remove();
    if (currentView()) (trigger.isConnected ? trigger : main).focus({ preventScroll: true });
  });
  dialog.addEventListener("keydown", onMessageKey);
  trigger.focus({ preventScroll: true });
  dialog.showModal();
  fillRendered(body, entry.text, false, () => dialog.open && dialog.isConnected && currentView());
}

const ENTRY_COLUMNS = ["#", "role", "at", "text"];

function entryRow(entry) {
  const row = el("tr");
  const button = el("button", String(entry.i), {
    type: "button",
    class: "entry-button",
    "aria-label": "Open message #" + entry.i,
    "aria-haspopup": "dialog",
  });
  append(
    row,
    append(el("td", null, { class: "num" }), button),
    el("td", entry.role, roleAttrs(entry.role)),
    el("td", compactAt(entry.at), { class: "at", title: entry.at }),
    el("td", firstLine(entry.text), { class: "clip" }),
  );
  row.addEventListener("click", () => openMemoryMessage(entry, button));
  return row;
}

function entriesTable(page) {
  const head = append(el("tr"), ...ENTRY_COLUMNS.map((name) => el("th", name, { scope: "col", ...(name === "#" ? { class: "num" } : {}) })));
  const body = el("tbody");
  if (page.items.length === 0) {
    append(body, stateRow(ENTRY_COLUMNS.length, emptyState("no entries in this page", true)));
  }
  page.items.forEach((entry) => append(body, entryRow(entry)));
  return append(el("r-table", null, { class: "stackable" }), append(el("table"), append(el("thead"), head), body));
}

function pagerButton(name, key, after, state) {
  const attrs = after === null
    ? { class: "btn", "aria-disabled": "true", "data-pager": name }
    : { class: "btn", href: buildHash({ ...state, after }), "data-pager": name };
  return append(el("a", name + " ", attrs), el("kbd", key));
}

function pager(page, state, bounds) {
  const older = olderAfter(state.after, PAGE_SIZE, bounds.lo);
  const newer = newerAfter(page.next_after, bounds.hi);
  return append(
    el("p", null, { class: "pager" }),
    pagerButton("older", "[", older, state),
    pagerButton("newer", "]", newer, state),
    el("span", pagerLabel(state.after, page.items.length, pagerScope(state.node, bounds.lo, bounds.hi))),
  );
}

function onPagerKey(event) {
  if (messageDialog?.open) return;
  const direction = pagerDirection(event, isTyping(event.target));
  const link = direction && document.querySelector('a[data-pager="' + direction + '"][href]');
  if (link) location.hash = link.getAttribute("href");
}

async function loadDetail(state, roots) {
  if (!state.node) {
    const after = state.after === null ? defaultAfter(roots.entries, PAGE_SIZE) : clampAfter(state.after, roots.entries, PAGE_SIZE);
    const page = await getJson("/api/memory/entries", { thread: state.thread, after, limit: PAGE_SIZE });
    return { zoom: null, page, after, lo: 0, hi: roots.entries };
  }
  const zoom = await getJson("/api/memory", { thread: state.thread, node: state.node });
  const { lo, hi } = zoom.node;
  const after = rangeAfter(state.after, lo, hi);
  const limit = Math.min(PAGE_SIZE, hi - after);
  const page = await getJson("/api/memory/entries", { thread: state.thread, after, limit });
  return { zoom, page, after, lo, hi };
}

async function loadMemory(state) {
  const [threads, roots] = await Promise.all([
    getJson("/api/memory/threads", {}),
    getJson("/api/memory", { thread: state.thread }),
  ]);
  const detail = await loadDetail(state, roots);
  document.getElementById("store").textContent = threads.store;
  return { threads: threads.threads, roots, detail };
}

function summaryBlock(node) {
  const host = el("div", null, { class: "summary" });
  if (node.summary === null) append(host, noSummary());
  else fillRendered(host, node.summary);
  return host;
}

function drawDetail(pane, state, detail, label) {
  const { zoom, page, after, lo, hi } = detail;
  pane.replaceChildren(crumbs(crumbParts(state.thread, zoom ? zoom.path : [], label)));
  if (zoom) append(pane, kv(detailPairs(zoom.node)), summaryBlock(zoom.node));
  append(pane, entriesTable(page), pager(page, { ...state, after }, { lo, hi }));
}

let detailGeneration = 0;

async function selectNode(list, item, screen, retried) {
  closeMemoryMessage();
  markSelected(list, item);
  const state = { thread: screen.ctx.thread, node: item.dataset.node, after: null };
  history.replaceState(null, "", buildHash(state));
  const mine = ++detailGeneration;
  const stop = delayedSpinner(screen.pane, "Loading detail\u2026");
  try {
    const detail = await loadDetail(state, screen.roots);
    if (mine !== detailGeneration) return;
    stop();
    drawDetail(screen.pane, state, detail, screen.label);
    if (retried) focusTarget(screen.pane);
  } catch (error) {
    if (mine !== detailGeneration) return;
    stop();
    const box = failure(error, () => selectNode(list, item, screen, true));
    screen.pane.replaceChildren(box);
    if (retried) focusRetry(box);
  }
}

function drawMemory(main, hashState, data) {
  const ctx = memoryCtx(hashState);
  const rows = sidebarRows(data.threads, hashState.thread);
  const label = [...rows.active, ...rows.merged].find((thread) => thread.name === hashState.thread)?.label ?? hashState.thread;
  const content = el("div", null, { class: "memory-content" });
  const layout = el("div", null, { class: "memory-layout" });
  main.replaceChildren(append(layout, threadSidebar(rows, hashState.thread), content));
  append(content, el("p", statLine(data.roots.stats), { class: "statline" }));
  if (data.roots.entries === 0) {
    append(content, emptyState("no entries yet"));
    return;
  }
  const pane = el("div", null, { class: "detail" });
  const screen = { ctx, pane, roots: data.roots, label };
  const { tree, list } = buildTree(data.roots.nodes, ctx, data.roots.entries, (from, item) => selectNode(from, item, screen));
  append(content, append(el("div", null, { class: "split" }), tree, pane));
  drawDetail(pane, { thread: hashState.thread, node: hashState.node }, data.detail, label);
  if (hashState.node) expandTo(list, hashState.node, ctx);
}
