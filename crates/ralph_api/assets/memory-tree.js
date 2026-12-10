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
