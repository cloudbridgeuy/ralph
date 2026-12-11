const { test } = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

function scripts() {
  const context = vm.createContext({
    document: { addEventListener() {}, getElementById() {} },
    window: { addEventListener() {} },
    location: { hash: "", replace() {} },
    URLSearchParams,
  });
  for (const name of ["memory.js", "app.js"]) {
    vm.runInContext(readFileSync(path.join(__dirname, "../../assets", name), "utf8"), context);
  }
  return context;
}

test("Tab wraps at either edge, including a single stop", () => {
  const { tabWrapIndex } = scripts();
  assert.equal(tabWrapIndex("Tab", false, 2, 3), 0);
  assert.equal(tabWrapIndex("Tab", true, 0, 3), 2);
  assert.equal(tabWrapIndex("Tab", true, 0, 1), 0);
  assert.equal(tabWrapIndex("Tab", false, 1, 3), null);
  assert.equal(tabWrapIndex("Escape", false, 2, 3), null);
});

for (const fails of [false, true]) {
  test("closed reader ignores late " + (fails ? "failure" : "success") + " during retry", async () => {
    const ctx = scripts();
    const effects = [];
    ctx.delayedSpinner = () => () => effects.push("stop");
    ctx.setRendered = () => effects.push("paint");
    ctx.failure = () => effects.push("failure");
    ctx.focusTarget = ctx.focusRetry = () => effects.push("focus");
    const host = { firstElementChild: {}, appendChild() {} };
    const pending = Promise.withResolvers();
    ctx.renderMarkdown = () => pending.promise;
    let current = true;
    const old = ctx.fillRendered(host, "A", true, () => current);
    current = false;
    ctx.renderMarkdown = async () => ({ html: "B" });
    await ctx.fillRendered({}, "B", false, () => true);
    if (fails) pending.reject(new Error("A"));
    else pending.resolve({ html: "A" });
    await old;
    assert.deepEqual(effects, ["paint", "stop", "stop"]);
  });
}
