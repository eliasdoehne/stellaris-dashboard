"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const logic = require("../../stellarisdashboard/dashboard_app/assets/logic.js");

test("daysToDate agrees with datamodel.days_to_date", () => {
  // the results of the Python function
  const dates = [
    [0, "2200.01.01"],
    [29, "2200.01.30"],
    [30, "2200.02.01"],
    [359, "2200.12.30"],
    [360, "2201.01.01"],
    [36000 + 45, "2300.02.16"],
    [12.9, "2200.01.13"],
    [-1, "2199.12.30"],
    [-360, "2199.01.01"],
    [-361, "2198.12.30"],
    [-0.5, "2200.01.01"], // Python's int() cuts off towards zero
    [-1.5, "2199.12.30"],
    [-2200 * 360, "0000.01.01"],
  ];
  for (const [days, date] of dates) assert.equal(logic.daysToDate(days), date, `day ${days}`);
});

test("dateToDays is the inverse of daysToDate", () => {
  assert.equal(logic.dateToDays("2200.01.01"), 0);
  assert.equal(logic.dateToDays("2201.02.03"), 392);
  assert.equal(logic.dateToDays("2199.12.30"), -1);
  for (let days = -800; days < 800; days++) assert.equal(logic.dateToDays(logic.daysToDate(days)), days);
});

test("ownerAt gives the owner after the latest change", () => {
  const changes = [10, 1, 20, null, 30, 0];
  assert.equal(logic.ownerAt(changes, 9), null);
  assert.equal(logic.ownerAt(changes, 10), 1);
  assert.equal(logic.ownerAt(changes, 19), 1);
  assert.equal(logic.ownerAt(changes, 20), null);
  assert.equal(logic.ownerAt(changes, 1000), 0); // a country key of 0 is an owner
  assert.equal(logic.ownerAt([], 5), null);
});

test("a timelapse ends with the end date", () => {
  assert.deepEqual(logic.timelapseDays(-5, 10, 5), [-5, 0, 5, 10]);
  assert.deepEqual(logic.timelapseDays(0, 11, 5), [0, 5, 10, 11]);
  assert.deepEqual(logic.timelapseDays(0, 1, 5), [0, 1]);
});

const plot = (style, ...values) => ({
  style,
  x: values[0].map((_, i) => i),
  traces: values.map((y) => ({ y })),
});
const build = (p, { hidden = [], normalize = false } = {}) => logic.buildLayers(p, new Set(hidden), normalize);

test("line plots keep their values, with gaps", () => {
  const p = plot("line", [1, null], [3, 4]);
  assert.deepEqual(build(p, { hidden: [0], normalize: true }), {
    layers: [{ trace: 1, group: null, values: [3, 4] }],
    net: null,
  });
  assert.deepEqual(build(p).layers[0].values, [1, null]);
});

test("stacked plots add up the visible traces", () => {
  const p = plot("stacked", [1, 2], [10, null], [100, 200]);
  assert.deepEqual(build(p).layers.map((l) => l.values), [[1, 2], [11, 2], [111, 202]]);
  assert.deepEqual(build(p, { hidden: [1] }).layers, [
    { trace: 0, group: "pos", values: [1, 2] },
    { trace: 2, group: "pos", values: [101, 202] },
  ]);
});

test("normalized stacks add up to 100 percent of the visible traces", () => {
  const p = plot("stacked", [1, 0], [3, 0], [96, 5]);
  assert.deepEqual(build(p, { hidden: [2], normalize: true }).layers.map((l) => l.values), [[25, 0], [100, 0]]);
});

test("budgets stack income and expenses apart, with the net result", () => {
  const p = plot("budget", [5, 6], [-2, -3], [4, -4]);
  assert.deepEqual(build(p, { normalize: true }), {
    layers: [
      { trace: 0, group: "pos", values: [5, 6] },
      { trace: 1, group: "neg", values: [-2, -3] },
      { trace: 2, group: "pos", values: [9, 6] },
      { trace: 2, group: "neg", values: [-2, -7] },
    ],
    net: [7, -1],
  });
  assert.deepEqual(build(p, { hidden: [0] }).net, [2, -7]);
  assert.equal(build(p, { hidden: [logic.NET_TRACE] }).net, null);
});

test("the layout of a chart is about everything but the values", () => {
  const traces = (...ys) => ys.map((y, i) => ({ key: i, name: `T${i}`, color: "#000000", y }));
  const layout = (p, options) => logic.chartLayout(p, build(p, options).layers, options && options.normalize);
  const p = { title: "Budget", style: "budget", x: [0, 1], traces: traces([1, 2], [-1, -2]) };
  const longer = { ...p, x: [0, 1, 2], traces: traces([1, 2, 3], [-1, -2, -3]) };
  assert.equal(layout(longer), layout(p));
  const others = [
    { ...p, traces: traces([1, 2]) },
    { ...p, traces: traces([1, 2], [-1, 2]) }, // now both income and expense: two layers
    { ...p, traces: traces([1, 2], [-1, -2], [0, 1]) },
    { ...p, traces: p.traces.map((t) => ({ ...t, color: "#ffffff" })) },
    { ...p, traces: p.traces.slice().reverse() },
  ];
  for (const other of others) assert.notEqual(layout(other), layout(p));
  assert.notEqual(layout(p, { hidden: [0] }), layout(p));
  const stacked = { ...p, style: "stacked" };
  assert.notEqual(layout(stacked, { normalize: true }), layout(stacked));
});

test("traces stay hidden when new data moves them", () => {
  const p = (...keys) => ({ traces: keys.map((key) => ({ key })) });
  const remap = (from, to, hidden) => [...logic.remapHidden(from, to, new Set(hidden))].sort((a, b) => a - b);
  assert.deepEqual(remap(p("a", "b"), p("c", "b", "a"), [0]), [2]);
  assert.deepEqual(remap(p("a", "b"), p("b"), [0]), []);
  assert.deepEqual(remap(p("a"), p("a", "b"), [logic.NET_TRACE, 0]), [logic.NET_TRACE, 0]);
});

test("a chart is zoomed if it does not show all of the x axis", () => {
  assert.equal(logic.zoomedRange(0, 10, [0, 5, 10]), null);
  assert.equal(logic.zoomedRange(-0.5, 0.5, [0]), null);
  assert.deepEqual(logic.zoomedRange(2, 10, [0, 5, 10]), { min: 2, max: 10 });
  assert.deepEqual(logic.zoomedRange(0, 9, [0, 5, 10]), { min: 0, max: 9 });
  assert.equal(logic.zoomedRange(null, null, [0, 5]), null);
  assert.equal(logic.zoomedRange(0, 1, []), null);
});

test("a page is refreshed once per import, and seldom while many are imported", () => {
  const page = { importNumber: "3", refreshedAt: 100000 };
  const due = (importNumber, importing, now, visible = true) =>
    logic.isRefreshDue(page, { importNumber, importing }, now, visible);
  assert.equal(due("3", false, 200000), false);
  assert.equal(due("4", false, 100001), true);
  assert.equal(due("1", false, 100001), true); // the dashboard was restarted
  assert.equal(due("", false, 200000), false);
  assert.equal(due("4", false, 200000, false), false);
  assert.equal(due("9", true, 104000), false);
  assert.equal(due("9", true, 115000), true);
});

test("which ledger pages start with the latest events", () => {
  for (const search of ["", "?level=everything&cat=war", "?country=3"]) assert.ok(logic.startsWithLatestEvents(search), search);
  for (const search of ["?order=oldest", "?before=2240", "?level=notable&year=2230", "?after=2200"]) {
    assert.ok(!logic.startsWithLatestEvents(search), search);
  }
});

test("the pointer in a chart finds the nearest save", () => {
  const saves = [0, 50, 100].map((x) => [x, "2210.01.01", "a.sav", [[null, "–"]]]);
  assert.equal(logic.nearestSave(saves, 90, 200), 1);
  assert.equal(logic.nearestSave(saves, 500, 200), 2);
  assert.equal(logic.nearestSave([], 1, 200), null);
});

test("the pointer in the chart of the backups finds the nearest game and date", () => {
  const long = [[0, 100], [50, 50], [100, 0]], short = [[0, 100], [50, 90]];
  assert.deepEqual(logic.nearestBackup([long, short], 100, 85, 200, 100), [1, 1]);
  assert.deepEqual(logic.nearestBackup([long, short], 100, 55, 200, 100), [0, 1]);
  assert.deepEqual(logic.nearestBackup([long], 190, 100, 200, 100), [0, 2]); // only the date matters
});

test("frames are slow once most of the last ones took too long", () => {
  const isSlow = logic.slowFrames(40, 4);
  assert.deepEqual([90, 90, 90].map(isSlow), [false, false, false]); // too few to tell
  assert.deepEqual([16, 16, 16, 16].map(isSlow), [true, false, false, false]);
  assert.deepEqual([90, 16, 90, 90].map(isSlow), [false, false, false, true]);
});
