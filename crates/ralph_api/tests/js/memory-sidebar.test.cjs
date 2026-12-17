const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const source = readFileSync(path.join(__dirname, "../../assets/memory.js"), "utf8");
const context = vm.createContext({});
vm.runInContext(source, context);

function row(name, parked = false, merged = false) {
  return { name, label: name, parked, merged };
}

function groups(threads, current = "main") {
  return structuredClone(context.sidebarRows(threads, current));
}

test("an empty store needs only the main link", () => {
  assert.deepEqual(groups([]), { active: [], merged: [], open: false });
});

test("active and archived rows keep their API order and flags", () => {
  const a = row("a", true);
  const b = row("b", false, true);
  const c = row("c");
  const d = row("d", true, true);
  const input = Object.freeze([a, b, c, d]);
  assert.deepEqual(groups(input, "a"), { active: [a, c], merged: [b, d], open: false });
});

test("a merged deep link opens its disclosure with the current row once", () => {
  const archive = row("archived", false, true);
  assert.deepEqual(groups([archive], "archived"), { active: [], merged: [archive], open: true });
  assert.equal(groups([archive]).open, false);
});

test("a requested ID absent from a successful listing is still selectable", () => {
  assert.deepEqual(groups([], "missing"), { active: [row("missing")], merged: [], open: false });
});

const app = readFileSync(path.join(__dirname, "../../assets/app.js"), "utf8");
const ui = vm.createContext({ URLSearchParams });
vm.runInContext(app.slice(0, app.indexOf("function el(")) + source, ui);
ui.el = (tag, text = null, attrs = {}) => ({ tag, text, attrs, children: [], replaceChildren(...children) { this.children = children; } });
ui.append = (parent, ...children) => (parent.children.push(...children), parent);
ui.pill = (text, label) => ui.el("pill", text, { label });

function elements(root, tag) {
  return [root, ...root.children.flatMap((child) => elements(child, tag))].filter((item) => item.tag === tag);
}

test("merged and parked rows show no row pill", () => {
  const nav = ui.threadSidebar(ui.sidebarRows([{ name: "t1", label: "done", parked: true, merged: true }], "t1"), "t1");
  assert.equal(elements(nav, "pill").length, 0);
  assert.equal(elements(nav, "details")[0].open, true);
});

test("named rows display labels and keep ID links", () => {
  const nav = ui.threadSidebar(ui.sidebarRows([{ name: "t10", label: "epic-4", parked: true, merged: false }], "t10"), "t10");
  const link = elements(nav, "a")[1];
  assert.equal(link.text, "epic-4");
  assert.equal(link.attrs.href, "#/memory?thread=t10");
  assert.equal(link.attrs["aria-current"], "page");
  assert.equal(elements(link, "pill")[0].text, "P");
  assert.equal(elements(link, "pill")[0].attrs.label, "parked");
});

test("duplicate labels across groups show both IDs", () => {
  const nav = ui.threadSidebar(ui.sidebarRows([{ name: "t1", label: "same" }, { name: "t10", label: "same", merged: true }], "t10"), "t10");
  assert.deepEqual(elements(nav, "a").slice(1).map((link) => link.text), ["same (t1)", "same (t10)"]);
});

test("breadcrumb displays the label while retaining ID range links", () => {
  const parts = structuredClone(ui.crumbParts("t10", ["0-3", "0-1"], "epic-4"));
  assert.equal(parts[1].label, "epic-4");
  assert.equal(parts[1].hash, "#/memory?thread=t10");
  assert.equal(parts[2].hash, "#/memory?thread=t10&node=0-3");
});


test("missing IDs stay distinct from a matching listed label", () => {
  const nav = ui.threadSidebar(ui.sidebarRows([{ name: "t1", label: "missing" }], "missing"), "missing");
  const links = elements(nav, "a").slice(1);
  assert.deepEqual(links.map((link) => link.text), ["missing (t1)", "missing"]);
  assert.equal(links[1].attrs.href, "#/memory?thread=missing");
  assert.equal(links[1].attrs["aria-current"], "page");
});

test("root and zoom draws retain the label and ID through node selection", async () => {
  ui.crumbs = (parts) => ui.el("crumbs", structuredClone(parts));
  ui.entriesTable = () => ui.el("table");
  ui.pager = (_, state) => ui.el("pager", null, { href: ui.buildHash({ ...state, after: 1 }) });
  ui.kv = () => ui.el("kv");
  ui.summaryBlock = () => ui.el("summary");
  ui.detailPairs = () => [];
  ui.markSelected = () => {};
  ui.delayedSpinner = () => () => {};
  ui.history = { replaceState: (_, __, hash) => { ui.hash = hash; } };
  ui.buildTree = (_, __, ___, select) => { ui.select = select; return { tree: ui.el("tree"), list: {} }; };
  const root = { zoom: null, page: {}, after: 0, lo: 0, hi: 4 };
  const main = ui.el("main");
  ui.drawMemory(main, { thread: "t10", node: "" }, {
    threads: [{ name: "t10", label: "epic-4" }],
    roots: { entries: 4, nodes: [], stats: { entries: 4, summarised: 0, blocks: 0 } },
    detail: root,
  });
  const pane = elements(main, "div").find((item) => item.attrs.class === "detail");
  assert.equal(pane.children[0].text[1].label, "epic-4");
  assert.equal(pane.children.at(-1).attrs.href, "#/memory?thread=t10&after=1");
  ui.loadDetail = async () => ({ ...root, zoom: { path: ["0-3"], node: {} } });
  await ui.select({}, { dataset: { node: "0-3" } });
  assert.equal(ui.hash, "#/memory?thread=t10&node=0-3");
  assert.equal(pane.children[0].text[1].label, "epic-4");
  assert.equal(pane.children[0].text[1].hash, "#/memory?thread=t10");
  assert.equal(pane.children.at(-1).attrs.href, "#/memory?thread=t10&node=0-3&after=1");
  ui.expandTo = () => {};
  const zoomMain = ui.el("main");
  ui.drawMemory(zoomMain, { thread: "t10", node: "0-3" }, {
    threads: [{ name: "t1", label: "epic-4" }, { name: "t10", label: "epic-4", merged: true }],
    roots: { entries: 4, nodes: [], stats: { entries: 4, summarised: 0, blocks: 0 } },
    detail: { ...root, zoom: { path: ["0-3"], node: {} } },
  });
  const zoomPane = elements(zoomMain, "div").find((item) => item.attrs.class === "detail");
  assert.equal(zoomPane.children[0].text[1].label, "epic-4 (t10)");
  assert.equal(zoomPane.children[0].text[1].hash, "#/memory?thread=t10");
});

test("legacy labels and main hash retain their fallbacks", () => {
  const nav = ui.threadSidebar(ui.sidebarRows([{ name: "legacy" }], "legacy"), "legacy");
  assert.equal(elements(nav, "a")[1].text, "legacy");
  assert.equal(ui.buildHash(ui.parseHash("#/?thread=t10&node=0-1&after=0")), "#/memory?thread=t10&node=0-1&after=0");
  assert.equal(ui.crumbParts("main", [])[1].label, "main");
});
