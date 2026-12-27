import assert from "node:assert/strict";
import test from "node:test";
import { PaneLayout, needsReview, snapshot, resolveSnapshot } from "../src/ui/workspace.js";
import { TransferQueue } from "../src/ui/transfers.js";

test("hidden tab replaces the focused pane, not its neighbor", () => {
  const layout = new PaneLayout();
  const tabs = ["a", "b", "c", "d", "e"];
  layout.reconcile("columns", tabs, "a");
  assert.deepEqual(layout.visible, ["a", "b"]);
  layout.reconcile("columns", tabs, "c");
  assert.deepEqual(layout.visible, ["c", "b"]);
  layout.reconcile("columns", tabs, "b");
  layout.reconcile("columns", tabs, "e");
  assert.deepEqual(layout.visible, ["c", "e"]);
  assert.equal(layout.remove("e"), "c");
  layout.reconcile("columns", tabs.slice(0, 4), "c");
  assert.deepEqual(layout.visible, ["c", "a"]);
});

test("all layouts preserve exactly one instance of every visible tab, including active", () => {
  const tabs = Array.from({ length: 16 }, (_, id) => ({ id }));
  const layout = new PaneLayout();
  for (let i = 0; i < 1000; i++) {
    const mode = ["single", "rows", "columns", "grid"][i % 4];
    const active = tabs[(i * 7) % tabs.length];
    layout.reconcile(mode, tabs, active);
    assert.equal(layout.visible.length, [1, 2, 2, 4][i % 4]);
    assert.equal(layout.visible[layout.focused], active);
    assert.equal(new Set(layout.visible).size, layout.visible.length);
  }
  layout.reconcile("grid", [], null);
  assert.equal(layout.visible.length, 0);
});

test("workspace never serializes draft, output, paths, direct connections or tunnel details", () => {
  const local = { id: "secret", local: { key: "bash" }, draft: "secret" };
  const ssh = { id: "secret", saved: "office", profile: { key: "secret" }, password: "secret" };
  const tunnel = { id: "secret", saved: "office", kind: "local", tunnel: {} };
  const items = [tunnel, ssh, { id: "secret" }, local, { closed: true, id: "x", saved: "stale" }];
  const plan = snapshot(items, { mode: "columns", split: [60, 50], visible: [local, ssh] }, local);
  assert.deepEqual(plan, {
    layout: "columns",
    split: [60, 50],
    visible: [1, 0],
    active: 1,
    tabs: [
      { type: "ssh", name: "office" },
      { type: "local", name: "bash" },
    ],
  });
  assert.equal(snapshot([tunnel], { mode: "single", visible: [tunnel] }, tunnel), null);
  const resolved = resolveSnapshot(plan, [{ name: "office" }], [{ key: "bash" }], () => ({
    auth: "password",
  }));
  assert.equal(resolved[0], null);
  assert.equal(resolved[1].shell.key, "bash");
});

test("paste review catches newlines, tabs and control bytes without triggering on plain Unicode", () => {
  for (const text of ["exit\r", "echo a\necho b", "\t", "\x1b[1m", "x\u2028y"])
    assert.equal(needsReview(text), true);
  assert.equal(needsReview("你好世界…"), false);
});

test("queue binds paths to their original tabs, cancels waiting work and releases references", async () => {
  const a = { name: "a" },
    b = { name: "b" };
  const requests = [];
  const wait = Promise.withResolvers();
  const queue = new TransferQueue({
    changed() {},
    available: (tab) => !!tab && !tab.closed,
    async execute(job) {
      requests.push([job.tab.name, job.path]);
      await wait.promise;
    },
  });
  queue.enqueue([
    { tab: a, path: "/a" },
    { tab: b, path: "/b" },
    { tab: a, path: "/c", file: {} },
    { tab: b, path: "/d" },
  ]);
  queue.cancel(queue.jobs[1]);
  a.closed = true;
  queue.detach(a);
  assert.equal(queue.jobs[2].file, null);
  assert.deepEqual(requests, [["a", "/a"]]);
  wait.resolve();
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(requests, [
    ["a", "/a"],
    ["b", "/d"],
  ]);
  assert.deepEqual(
    queue.jobs.map((j) => j.state),
    ["done", "cancelled", "cancelled", "done"],
  );
  assert(queue.jobs.every((j) => !j.tab && !j.file));
  queue.clear();
  assert.equal(queue.jobs.length, 0);
});

test("retry is explicit, does not block following files, and cannot migrate to a new tab", async () => {
  const tab = { name: "dev" };
  let n = 0;
  const queue = new TransferQueue({
    changed() {},
    available: (t) => !!t && !t.closed,
    async execute() {
      if (!n++) throw Error("busy");
    },
  });
  assert.equal(queue.enqueue(Array(101).fill({ tab })), false);
  queue.enqueue([
    { tab, path: "a", file: {} },
    { tab, path: "b" },
  ]);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(
    queue.jobs.map((j) => j.state),
    ["error", "done"],
  );
  const item = queue.jobs[0];
  assert.equal(item.error, "busy");
  queue.retry(item);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(item.state, "done");
  assert.equal(item.file, null);
  assert.equal(n, 3);
});
