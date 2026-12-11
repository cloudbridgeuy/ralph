const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

class Node {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.children = [];
    this.attrs = {};
    this.value = "";
  }
  setAttribute(name, value) { this.attrs[name] = String(value); }
  getAttribute(name) { return this.attrs[name] ?? null; }
  get textContent() { return this.value + this.children.map((child) => child.textContent).join(""); }
  set textContent(value) { this.value = String(value); this.children = []; }
  appendChild(child) {
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  replaceWith(child) {
    const parent = this.parentNode;
    parent.children.splice(parent.children.indexOf(this), 1, child);
    child.parentNode = parent;
    this.parentNode = null;
  }
  querySelectorAll(tag) {
    return this.children.flatMap((child) => [
      ...(child.tagName === tag.toUpperCase() ? [child] : []),
      ...child.querySelectorAll(tag),
    ]);
  }
  querySelector(tag) { return this.querySelectorAll(tag)[0] || null; }
}

function scripts() {
  const document = {
    addEventListener() {}, getElementById() {},
    createElement: (tag) => new Node(tag),
  };
  const context = vm.createContext({
    document,
    window: { addEventListener() {} },
    location: { hash: "", replace() {} },
    URLSearchParams,
  });
  for (const name of ["memory.js", "app.js"]) {
    vm.runInContext(readFileSync(path.join(__dirname, "../../assets", name), "utf8"), context);
  }
  return context;
}

function sample(source, language) {
  const block = new Node("r-code");
  if (language) block.setAttribute("data-lang", language);
  const pre = block.appendChild(new Node("pre"));
  pre.setAttribute("tabindex", "0");
  const code = pre.appendChild(new Node("code"));
  const syntax = code.appendChild(new Node("span"));
  syntax.textContent = source;
  return { block, pre, code, syntax };
}

test("codeLineCount counts logical lines without a phantom trailing line", () => {
  const { codeLineCount } = scripts();
  const cases = [
    ["", 0], ["\n", 1], ["\n\n", 2], ["a", 1], ["a\n", 1],
    ["a\n\n", 2], ["a\n\nb", 3], ["a\r\nb\r\n", 2],
    ["\n".repeat(256 * 1024), 256 * 1024],
  ];
  for (const [source, count] of cases) {
    assert.equal(codeLineCount(source), count, JSON.stringify(source.slice(0, 20)));
  }
});

test("setRendered frames each original code node with a separate labelled gutter", () => {
  const ctx = scripts();
  const samples = [
    sample("a\n\nb\n", "rust"),
    sample("<x>\n", "nosuchlang"),
    sample("", null),
  ];
  const host = new Node("div");
  Object.defineProperty(host, "innerHTML", { set(html) {
    assert.equal(html, "rendered");
    for (const item of samples) this.appendChild(item.block);
  } });
  ctx.setRendered(host, "rendered");
  assert.equal(host.children.length, 3);
  for (const [index, item] of samples.entries()) {
    const frame = host.children[index];
    assert.equal(frame.tagName, "FIGURE");
    assert.notEqual(frame.getAttribute("data-code-frame"), null);
    assert.equal(frame.children.length, 3);
    const [caption, gutter, block] = frame.children;
    assert.equal(caption.tagName, "FIGCAPTION");
    assert.equal(caption.children.length, 2);
    assert.equal(caption.children[0].tagName, "SPAN");
    assert.equal(caption.children[0].textContent, ["rust", "nosuchlang", "text"][index]);
    assert.equal(caption.children[1].tagName, "SPAN");
    assert.equal(caption.children[1].textContent, ["3 lines", "1 line", "0 lines"][index]);
    assert.equal(gutter.tagName, "SPAN");
    assert.equal(gutter.getAttribute("aria-hidden"), "true");
    assert.equal(gutter.children.length, [3, 1, 0][index]);
    assert.ok(gutter.children.every((marker) => marker.tagName === "I" && marker.textContent === ""));
    assert.equal(block, item.block);
    assert.equal(block.querySelector("pre"), item.pre);
    assert.equal(block.querySelector("code"), item.code);
    assert.equal(item.code.children[0], item.syntax);
    assert.equal(item.code.textContent, ["a\n\nb\n", "<x>\n", ""][index]);
    assert.equal(item.pre.getAttribute("tabindex"), "0");
  }
});

test("setRendered leaves non-code content alone", () => {
  const ctx = scripts();
  const host = new Node("div");
  const graph = new Node("svg");
  Object.defineProperty(host, "innerHTML", { set() { this.appendChild(graph); } });
  ctx.setRendered(host, "graph");
  assert.equal(host.children[0], graph);
});
