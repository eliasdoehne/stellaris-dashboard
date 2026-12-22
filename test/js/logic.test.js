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
