"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const geometry = require("../../stellarisdashboard/dashboard_app/assets/galaxy_geometry.js");
const { OPEN_SPACE, UNCLAIMED } = geometry;

// A ring-shaped galaxy, the same in every run, with lanes that give a radius of about 25.
function galaxy(n = 300) {
  let seed = 7;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const xs = [];
  const ys = [];
  for (let i = 0; i < n; i++) {
    const r = 100 + 300 * Math.sqrt(random());
    const angle = 2 * Math.PI * random();
    xs.push(r * Math.cos(angle));
    ys.push(r * Math.sin(angle));
  }
  // two more systems, whose distance sets the radius
  xs.push(1000, 1000 + 25 / 1.05);
  ys.push(0, 0);
  return { xs, ys, lanes: [n, n + 1] };
}

const { xs, ys, lanes } = galaxy();
const territory = geometry.buildTerritory(xs, ys, lanes);
const ringPoints = (t, i) => t.rings[i].flatMap((v) => [t.verts[2 * v], t.verts[2 * v + 1]]);

test("the cells are counterclockwise and stay within the radius", () => {
  assert.ok(Math.abs(territory.radius - 25) < 1e-9);
  xs.forEach((x, i) => {
    const points = ringPoints(territory, i);
    assert.equal(territory.rings[i].length, territory.sides[i].length);
    assert.ok(geometry.signedArea(points) > 0);
    for (let k = 0; k < points.length; k += 2) {
      assert.ok(Math.hypot(points[k] - x, points[k + 1] - ys[i]) <= 25 + 1e-2);
    }
  });
});

test("two neighbours have the same edge, in opposite directions", () => {
  const edges = new Map();
  territory.rings.forEach((ring, i) =>
    ring.forEach((v, k) => {
      const side = territory.sides[i][k];
      if (side !== OPEN_SPACE) edges.set(`${v},${ring[(k + 1) % ring.length]}`, [i, side]);
    })
  );
  assert.ok(edges.size > 500);
  for (const [edge, [i, side]] of edges) {
    assert.deepEqual(edges.get(edge.split(",").reverse().join(",")), [side, i]);
  }
});

test("a lone system gets a disc", () => {
  const t = geometry.buildTerritory([0, 500, 0], [0, 0, 500], []);
  assert.ok(t.sides[0].every((side) => side === OPEN_SPACE));
  assert.ok(Math.abs(geometry.signedArea(ringPoints(t, 0)) / (Math.PI * t.radius ** 2) - 1) < 0.02);
  assert.equal(t.systemAt(3, 3), 0);
  assert.equal(t.systemAt(250, 0), -1);
});

test("systems at the same place and an empty galaxy", () => {
  const t = geometry.buildTerritory([0, 0, 30], [0, 0, 0], [0, 2]);
  assert.ok(t.rings[0].length > 2 && t.rings[1].length === 0);
  const empty = geometry.buildTerritory([], [], []);
  assert.deepEqual(empty.rings, []);
  assert.equal(empty.systemAt(0, 0), -1);
});

test("the outline of a country surrounds its systems and nothing else", () => {
  // the systems on the right belong to country 0, those on the left to country 1
  const owner = Int32Array.from(xs, (x) => (x > 900 ? UNCLAIMED : x > 0 ? 0 : 1));
  const countries = geometry.countryBorders(territory, owner, 3);
  assert.deepEqual(countries[2], { systems: [], edges: [] });
  for (const country of [0, 1]) {
    const { systems, edges } = countries[country];
    const cells = systems.reduce((sum, i) => sum + geometry.signedArea(ringPoints(territory, i)), 0);
    const loops = geometry.countryOutline(territory, edges);
    const area = loops.reduce((sum, loop) => sum + geometry.signedArea(loop), 0);
    assert.ok(area > 0.9 * cells && area < 1.15 * cells, `${area} of ${cells}`);
  }
});

test("two countries draw their common border in the same place", () => {
  const owner = Int32Array.from(xs, (x) => (x > 900 ? UNCLAIMED : x > 0 ? 0 : 1));
  const [first, second] = geometry.countryBorders(territory, owner, 2).map(({ edges }) => {
    const points = new Set();
    for (const loop of geometry.countryOutline(territory, edges)) {
      for (let k = 0; k < loop.length; k += 2) points.add(`${loop[k].toFixed(6)},${loop[k + 1].toFixed(6)}`);
    }
    return points;
  });
  let shared = 0;
  for (let i = 0; i < owner.length; i++) {
    if (owner[i] === 0) shared += territory.sides[i].filter((side) => side >= 0 && owner[side] === 1).length;
  }
  assert.ok(shared > 5);
  assert.ok([...first].filter((point) => second.has(point)).length >= shared);
});

test("connected parts, the largest first", () => {
  const line = geometry.buildTerritory([0, 20, 40, 200, 220], [0, 0, 0, 0, 0], [0, 1, 1, 2, 3, 4]);
  assert.deepEqual(geometry.connectedParts(line, [3, 4, 0, 1, 2]), [[0, 1, 2], [3, 4]]);
  assert.deepEqual(geometry.connectedParts(line, [0, 2]), [[0], [2]]);
});

test("the letters of a name are inside the territory, in reading order", () => {
  const measure = (text) => 0.6 * text.length;
  const quarter = xs.flatMap((x, i) => (x > 0 && x < 900 && ys[i] > 0 ? [i] : []));
  const [systems, second] = geometry.connectedParts(territory, quarter);
  const [letters] = geometry.layoutCountryName(territory, "Greater Terran Union", systems, measure);
  assert.equal(letters.map((l) => l.ch).join("").replace(/ /g, ""), "GREATERTERRANUNION");
  const inside = letters.filter((l) => systems.includes(territory.systemAt(l.x, l.y)));
  assert.ok(inside.length >= 0.95 * letters.length);
  assert.ok(letters.every((l) => l.size > 0 && Math.abs(l.angle) < Math.PI / 2));
  assert.ok(letters[3].x > letters[0].x);
  // a second part that is almost as large has the name as well
  assert.ok(second.length >= 0.4 * systems.length);
  assert.deepEqual(geometry.layoutCountryName(territory, "One", quarter, measure).map((place) => place.length), [3, 3]);
  assert.deepEqual(geometry.layoutCountryName(territory, "Nobody", [], measure), []);
  // a single system
  assert.deepEqual(geometry.layoutCountryName(territory, "One", [0], measure).map((place) => place.length), [3]);
});
