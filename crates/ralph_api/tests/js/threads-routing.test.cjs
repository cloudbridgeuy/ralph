const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

function setup() {
  const location = { hash: "#/threads" };
  const document = {
    addEventListener() {},
    createTextNode: (text) => ({ text, children: [] }),
    querySelectorAll: () => [],
  };
  const context = vm.createContext({ URLSearchParams, location, document });
  context.el = (tag, text = null, attrs = {}) => ({
    tag, text, attrs: { ...attrs }, dataset: {}, children: [], handlers: {}, classList: { toggle() {} },
    setAttribute(key, value) { this.attrs[key] = value; },
    getAttribute(key) { return this.attrs[key]; },
    removeAttribute(key) { delete this.attrs[key]; },
    addEventListener(key, handler) { this.handlers[key] = handler; },
    click() { this.handlers.click?.(); },
    focus() {},
    replaceChildren(...children) { this.children = children; },
    replaceWith(next) { this.replacement = next; },
    closest(selector) { return selector.startsWith("tr[") ? this : null; },
  });
  context.append = (parent, ...children) => (parent.children.push(...children), parent);
  context.svgEl = (tag, attrs) => context.el(tag, null, attrs);
  context.setRendered = () => {};
  context.extentCell = () => context.el("extent");
  context.crumbs = (parts) => context.el("crumbs", parts);
  context.history = { replaceState: (_, __, hash) => { context.replaced = hash; } };
  context.buildHash = ({ thread }) => "#/memory?" + new URLSearchParams({ thread });
  context.parseHash = (hash) => ({ route: hash.split("?")[0].slice(1) });
  context.isTyping = () => false;
  vm.runInContext('const AT_SHAPE = /^(\\d{4}-\\d{2}-\\d{2})T(\\d{2}:\\d{2})/;', context);
  vm.runInContext(readFileSync(path.join(__dirname, "../../assets/threads.js"), "utf8"), context);
  return context;
}

function row(id, name = "same") {
  return { id, name, kind: "thread", state: "open", base: 0, created: "2026-01-01T00:00:00Z", messages: 1, workers: 0, unread: 0, svg: "" };
}

function elements(root, tag) {
  return [root, ...root.children.flatMap((child) => elements(child, tag))].filter((item) => item.tag === tag);
}

function screen(context) {
  const main = context.el("main");
  context.drawThreads(main, { store: "store", rows: [{ kind: "head", name: "main", messages: 2 }, row("t1"), row("t10")] }, null);
  return main;
}

test("second duplicate is selected by ID", () => {
  const ui = setup();
  assert.equal(ui.threadPick([row("t1"), row("t10")], "t10").row?.id, "t10");
});

test("click selects the second duplicate by ID and opens its memory", () => {
  const ui = setup();
  const main = screen(ui);
  const rows = elements(main, "tr").filter((item) => item.handlers.click);
  rows[1].click();
  assert.equal(ui.replaced, "#/threads?thread=t10");
  const pane = elements(main, "r-box").find((item) => item.replacement)?.replacement;
  assert.equal(elements(pane, "a")[0].attrs.href, "#/memory?thread=t10");
});

test("memory link uses the selected ID", () => {
  const ui = setup();
  const pane = ui.threadDetail(row("t10"), { messages: 2 });
  assert.equal(elements(pane, "a")[0].attrs.href, "#/memory?thread=t10");
});

test("Enter opens the focused thread ID", () => {
  const ui = setup();
  const target = { dataset: { name: "same", id: "t10" }, closest: (selector) => selector.startsWith("tr[") ? target : null, getAttribute: () => "true" };
  ui.document.querySelectorAll = () => [target];
  ui.onThreadsKey({ key: "Enter", target, preventDefault() {} });
  assert.equal(ui.location.hash, "#/memory?thread=t10");
});

test("exact ID takes precedence over another row's matching label", () => {
  const ui = setup();
  assert.equal(ui.threadPick([row("t1", "t10"), row("t10", "other")], "t10").row.id, "t10");
});

test("legacy names choose the first selectable match, excluding head and dropped", () => {
  const ui = setup();
  const rows = [{ kind: "head", name: "same" }, { kind: "dropped", id: "old", name: "same" }, row("t1"), row("t10")];
  assert.equal(ui.threadPick(rows, "same").row.id, "t1");
  assert.equal(ui.threadPick(rows, null).row.id, "t1");
  assert.equal(ui.threadPick(rows, "absent").missing, true);
});

test("duplicate rows keep separate selection keys and human labels", () => {
  const ui = setup();
  const main = screen(ui);
  const rows = elements(main, "tr").filter((item) => item.handlers.click);
  assert.deepEqual(rows.map((item) => item.dataset.id), ["t1", "t10"]);
  rows[1].click();
  assert.equal(rows[0].attrs["aria-selected"], undefined);
  assert.equal(rows[1].attrs["aria-selected"], "true");
  const pane = elements(main, "r-box").find((item) => item.replacement).replacement;
  assert.equal(elements(pane, "a")[0].text, "Open the memory of same →");
  assert.equal(elements(pane, "span").find((item) => item.attrs.class === "title").text, "same");
  const trail = elements(main, "crumbs")[0].replacement;
  assert.equal(trail.text[1].label, "same");
  assert.deepEqual(elements(pane, "span").filter((item) => item.attrs.class === "cmd").map((item) => item.text), ["ralph chat --thread t10", "ralph thread pull t10", "ralph thread merge t10"]);
});

test("missing suggestions use IDs and show labels", () => {
  const ui = setup();
  const links = elements(ui.threadsMissing("lost", [row("t1", "same name"), row("t10", "same name")]), "a");
  assert.deepEqual(links.map((link) => [link.text, link.attrs.href]), [["same name", "#/threads?thread=t1"], ["same name", "#/threads?thread=t10"]]);
  assert.deepEqual(Array.from(ui.threadCommands("t10", "parked")), ["ralph thread revive t10", "ralph thread drop t10"]);
});

test("Space selects a focused row without opening memory", () => {
  const ui = setup();
  const main = screen(ui);
  const rows = elements(main, "tr").filter((item) => item.handlers.click);
  ui.document.querySelectorAll = () => rows;
  let prevented = false;
  ui.onThreadsKey({ key: " ", target: rows[1], preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  assert.equal(ui.replaced, "#/threads?thread=t10");
  assert.equal(ui.location.hash, "#/threads");
});
