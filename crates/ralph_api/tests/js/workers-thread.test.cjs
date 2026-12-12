const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

for (const route of ["/workers", "/schedules", "/watches"]) test(`${route} links to distinct memory scopes`, () => {
  const node = (tag) => ({
    tag, textContent: "", attrs: {}, children: [],
    setAttribute(name, value) { this.attrs[name] = value; },
    appendChild(child) { this.children.push(child); },
  });
  const document = {
    createElement: node,
    createTextNode: (text) => ({ tag: "#text", textContent: text, children: [] }),
  };
  const context = vm.createContext({ document, URLSearchParams });
  const asset = (name) => readFileSync(path.join(__dirname, "../../assets", name), "utf8");
  const app = asset("app.js").split('document.addEventListener("click", onSkip);')[0];
  vm.runInContext(asset("memory.js") + "\n" + app, context);
  const spec = vm.runInContext(`LISTS["${route}"]`, context);
  const row = (name, label) => ({ id: "same", thread: { name, label }, harness: "claude", state: "running", tone: "ok", pending_count: 0, kind: "normal", status: "pending", at: "now", started_at: "now" });
  const rows = [row("main", "main"), row("legacy", "legacy"), row("t1", "<b>same</b>"), row("t2", "<b>same</b>")];
  const table = context.listTable(spec, rows);
  const body = table.children[0].children[1];
  assert.equal(body.children.length, 4);
  const links = body.children.map((row) => row.children[1].children[0]);
  assert.ok(links.every((link) => link.tag === "a"));
  assert.deepEqual(links.map((link) => [link.tag, link.textContent, link.attrs.href]), [
    ["a", "main", "#/memory"],
    ["a", "legacy", "#/memory?thread=legacy"],
    ["a", "<b>same</b> (t1)", "#/memory?thread=t1"],
    ["a", "<b>same</b> (t2)", "#/memory?thread=t2"],
  ]);
  assert.ok(links.every((link) => link.children.length === 0));
});
