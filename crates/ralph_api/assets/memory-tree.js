function containsNode(id, target) {
  const outer = idRange(id);
  const inner = idRange(target);
  return id !== target && outer.lo <= inner.lo && inner.hi <= outer.hi;
}

function treeStep(id, target, expandable) {
  if (id === target) return "here";
  if (!containsNode(id, target)) return null;
  return expandable ? "descend" : "here";
}

function leafRootKey(target) {
  const range = idRange(target);
  return range.lo === range.hi ? "e" + range.lo : null;
}

function navTarget(key, rows, at) {
  const row = rows[at];
  if (!row) return null;
  if (key === "ArrowDown") return at + 1 < rows.length ? { focus: at + 1 } : null;
  if (key === "ArrowUp") return at > 0 ? { focus: at - 1 } : null;
  if (key === "Home") return { focus: 0 };
  if (key === "End") return { focus: rows.length - 1 };
  if (key === "ArrowRight") {
    if (!row.expandable) return null;
    if (!row.expanded) return { toggle: true };
    const next = rows[at + 1];
    return next && next.level > row.level ? { focus: at + 1 } : null;
  }
  if (key === "ArrowLeft") {
    if (row.expandable && row.expanded) return { toggle: true };
    for (let up = at - 1; up >= 0; up -= 1) {
      if (rows[up].level < row.level) return { focus: up };
    }
  }
  return null;
}

function treeButtons(tree) {
  return Array.from(tree.querySelectorAll('li[role="treeitem"] > button'));
}

function visibleRows(tree) {
  return treeButtons(tree)
    .map((button) => button.parentElement)
    .filter((item) => !item.parentElement.closest('li[aria-expanded="false"]'));
}

function rowModel(item) {
  return {
    level: Number(item.getAttribute("aria-level")),
    expandable: item.hasAttribute("aria-expanded"),
    expanded: item.getAttribute("aria-expanded") === "true",
  };
}

function setActive(tree, button) {
  treeButtons(tree).forEach((other) => other.setAttribute("tabindex", other === button ? "0" : "-1"));
}

function onTreeKey(tree, event) {
  const inItem = event.target.closest('[role="treeitem"]');
  const button = event.target.closest('li[role="treeitem"] > button') || (inItem && parentButton(event.target));
  if (!button) return;
  const items = visibleRows(tree);
  const at = items.indexOf(button.parentElement);
  const target = navTarget(event.key, items.map(rowModel), at);
  if (!target) return;
  event.preventDefault();
  if (target.toggle) button.click();
  else items[target.focus].firstElementChild.focus();
}

function chevron() {
  const svg = svgEl("svg", { class: "chev", viewBox: "0 0 8 8", "aria-hidden": "true" });
  return append(svg, svgEl("path", { d: "M2.5 1l3.5 3-3.5 3" }));
}

function extentCell(extent) {
  const span = extent && extentSpan(extent.lo, extent.hi, extent.total);
  if (!span) return el("span", null, { class: "extent" });
  const svg = svgEl("svg", { class: "extent", viewBox: "0 0 100 6", preserveAspectRatio: "none", "aria-hidden": "true" });
  return append(
    svg,
    svgEl("rect", { class: "track", y: "2", width: "100", height: "2" }),
    svgEl("rect", { class: "span", x: percent(span.x), width: percent(span.width), height: "6" }),
  );
}

function summaryCell(summary, at) {
  const cell = el("span", null, { class: "sum" });
  if (at !== undefined) {
    append(cell, el("span", compactAt(at), { class: "at", title: at }), document.createTextNode(" "));
  }
  if (summary === null) append(cell, noSummary());
  else if (summary) append(cell, document.createTextNode(oneLine(summary)));
  return cell;
}

function idLabel(label, role) {
  const id = el("span", label, { class: "id" });
  if (role !== undefined) append(id, document.createTextNode(" "), el("span", role, roleAttrs(role)));
  return id;
}

function treeItem(level, key, label, cells, expandable) {
  const item = el("li", null, { role: "treeitem", "aria-level": String(level) });
  if (expandable) item.setAttribute("aria-expanded", "false");
  const button = el("button", null, { type: "button", tabindex: "-1" });
  button.dataset.key = key;
  for (let guide = 1; guide < level; guide += 1) append(button, el("span", null, { class: "g" }));
  if (expandable) append(button, chevron());
  append(button, idLabel(label, cells.role));
  append(item, button);
  append(item, el("span", cells.count === undefined ? null : String(cells.count), { class: "n" }));
  append(item, extentCell(cells.extent), summaryCell(cells.summary, cells.at));
  if (expandable) append(item, el("ul", null, { role: "group" }));
  return item;
}

function nodeItem(level, node, total) {
  const cells = {
    count: node.hi - node.lo,
    extent: { lo: node.lo, hi: node.hi, total },
    summary: node.summary,
  };
  const item = treeItem(level, node.id, rangeLabel(node.lo, node.hi - 1), cells, !node.folded);
  item.dataset.node = node.id;
  return item;
}

function entryItem(level, entry) {
  const cells = { role: entry.role, at: entry.at, summary: firstLine(entry.text) };
  const item = treeItem(level, "e" + entry.i, "#" + entry.i, cells, true);
  item.dataset.entry = entry.text;
  return item;
}

function setExpanded(item, expanded) {
  item.setAttribute("aria-expanded", String(expanded));
}

function rowItem() {
  return el("li", null, { role: "none" });
}

async function openEntry(item) {
  const group = item.querySelector(':scope > ul[role="group"]');
  const row = rowItem();
  append(group, row);
  await fillRendered(row, item.dataset.entry);
}

function zoomRows(zoom) {
  return zoom.children.map((child) => ({ row: child.kind === "block" ? "node" : "entry", child }));
}

function drawRow(level, row, total) {
  return row.row === "node" ? nodeItem(level, row.child, total) : entryItem(level, row.child);
}

function clearRows(group) {
  group.querySelectorAll(":scope > li").forEach((row) => row.remove());
}

async function openNode(item, ctx, retried) {
  const group = item.querySelector(':scope > ul[role="group"]');
  clearRows(group);
  const level = Number(item.getAttribute("aria-level")) + 1;
  const total = Number(item.closest("r-tree").dataset.total);
  const mine = generation;
  const stop = delayedSpinner(group, "Loading entries\u2026");
  try {
    const zoom = await getJson("/api/memory", { thread: ctx.thread, node: item.dataset.node });
    stop();
    if (mine !== generation) return;
    zoomRows(zoom).forEach((row) => append(group, drawRow(level, row, total)));
    if (retried) {
      const first = group.querySelector(':scope > li[role="treeitem"] > button');
      (first || parentButton(item)).focus();
    }
  } catch (error) {
    stop();
    clearRows(group);
    const row = rowItem();
    append(group, row);
    const box = failure(error, () => openNode(item, ctx, true), true);
    row.appendChild(box);
    if (retried) focusRetry(box);
  }
}

async function toggleItem(item, ctx) {
  if (item.getAttribute("aria-expanded") === "true") return setExpanded(item, false);
  setExpanded(item, true);
  if (item.dataset.loaded) return;
  item.dataset.loaded = "1";
  if (item.dataset.node) await openNode(item, ctx);
  else await openEntry(item);
}

function markSelected(list, item) {
  list.querySelectorAll('li[aria-selected]').forEach((other) => other.removeAttribute("aria-selected"));
  item.setAttribute("aria-selected", "true");
}

function selectRow(tree, item) {
  markSelected(tree, item);
  item.firstElementChild.focus();
}

async function expandTo(tree, target, ctx) {
  let scope = tree;
  for (let depth = 0; depth < 64; depth += 1) {
    const items = Array.from(scope.querySelectorAll(':scope li[data-node]'));
    const stepOf = (item) => treeStep(item.dataset.node, target, item.hasAttribute("aria-expanded"));
    const next = items.find((item) => stepOf(item) !== null);
    if (!next) {
      const key = depth === 0 ? leafRootKey(target) : null;
      const button = key && tree.querySelector(':scope > li > button[data-key="' + key + '"]');
      if (button) selectRow(tree, button.parentElement);
      else if (depth > 0) selectRow(tree, scope);
      return;
    }
    const step = stepOf(next);
    if (next.getAttribute("aria-expanded") === "false") await toggleItem(next, ctx);
    if (step === "here") return selectRow(tree, next);
    scope = next;
  }
}

function buildTree(roots, ctx, total, onSelect) {
  const tree = el("r-tree", null, { "data-total": String(total) });
  const list = el("ul", null, { role: "tree" });
  append(tree, list);
  rootRows(roots).forEach((row) => append(list, drawRow(1, row, total)));
  list.addEventListener("click", (event) => {
    const button = event.target.closest('li[role="treeitem"] > button');
    if (!button) return;
    const item = button.parentElement;
    if (item.dataset.node && item.getAttribute("aria-selected") !== "true") onSelect(list, item);
    if (item.hasAttribute("aria-expanded")) toggleItem(item, ctx);
  });
  list.addEventListener("keydown", (event) => onTreeKey(list, event));
  list.addEventListener("focusin", (event) => {
    if (event.target.matches('li[role="treeitem"] > button')) setActive(list, event.target);
  });
  const first = treeButtons(list)[0];
  if (first) setActive(list, first);
  return { tree, list };
}
