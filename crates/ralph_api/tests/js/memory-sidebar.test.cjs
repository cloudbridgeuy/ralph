const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const source = readFileSync(path.join(__dirname, "../../assets/memory.js"), "utf8");
const context = vm.createContext({});
vm.runInContext(source, context);

function row(name, parked = false, merged = false) {
  return { name, parked, merged };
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
