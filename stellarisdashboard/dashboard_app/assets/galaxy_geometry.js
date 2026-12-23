/* The geometry of the galaxy map: the territory of each system, the outlines of countries and the placement
 * of their names. It needs no page, so Node can load it for the tests in test/js.
 *
 * The territory of a system is its Voronoi cell, cut to a disc, so that borders are round towards empty
 * space. Everything is in map coordinates, with y pointing up.
 */
(function () {
  "use strict";

  const OPEN_SPACE = -2; // across the edge of a cell: no system within reach
  const UNCLAIMED = -1; // a system without an owner

  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi);

  // ---------------------------------------------------------------- the cells of the systems
  const ARC_STEP = Math.PI / 18;
  const SNAP = 1e-3; // corners closer than this are the same
  const RASTER_STEPS = 8; // raster cells per radius

  // A little over the median length of the hyperlanes: neighbours merge, lone systems get a small bubble.
  function territoryRadius(xs, ys, lanes) {
    const lengths = [];
    for (let j = 0; j < lanes.length; j += 2) {
      lengths.push(Math.hypot(xs[lanes[j]] - xs[lanes[j + 1]], ys[lanes[j]] - ys[lanes[j + 1]]));
    }
    if (!lengths.length) return 20;
    lengths.sort((a, b) => a - b);
    return 1.05 * lengths[lengths.length >> 1] || 20;
  }

  // Numbers the corners, with the same number for the same corner of two cells.
  function cornerIndex() {
    const verts = []; // flat x, y
    const buckets = new Map();
    const size = 10 * SNAP;
    const id = (x, y) => {
      const bx = Math.round(x / size);
      const by = Math.round(y / size);
      for (let dx = -1; dx <= 1; dx++) {
        for (let dy = -1; dy <= 1; dy++) {
          for (const v of buckets.get(`${bx + dx},${by + dy}`) || []) {
            if (Math.abs(verts[2 * v] - x) < SNAP && Math.abs(verts[2 * v + 1] - y) < SNAP) return v;
          }
        }
      }
      const v = verts.length / 2;
      verts.push(x, y);
      const key = `${bx},${by}`;
      if (!buckets.has(key)) buckets.set(key, []);
      buckets.get(key).push(v);
      return v;
    };
    return { verts, id };
  }

  // The part of a convex polygon that is closer to the origin than to (dx, dy). The corners are
  // {x, y, side}: side is what is across the edge that starts there.
  function cutTowards(polygon, dx, dy, side) {
    const half = (dx * dx + dy * dy) / 2;
    const over = polygon.map((p) => p.x * dx + p.y * dy - half);
    if (over.every((d) => d <= 0)) return polygon;
    const result = [];
    polygon.forEach((p, i) => {
      const k = (i + 1) % polygon.length;
      const q = polygon[k];
      if (over[i] <= 0) result.push(p);
      if (over[i] <= 0 === over[k] <= 0) return;
      const t = over[i] / (over[i] - over[k]);
      const cut = { x: p.x + (q.x - p.x) * t, y: p.y + (q.y - p.y) * t };
      cut.side = over[i] <= 0 ? side : p.side;
      result.push(cut);
    });
    return result;
  }

  // Cuts a counterclockwise polygon around the origin to a disc.
  function cutToDisc(polygon, r) {
    const pieces = []; // the parts of the edges inside the disc
    polygon.forEach((p, i) => {
      const q = polygon[(i + 1) % polygon.length];
      const dx = q.x - p.x;
      const dy = q.y - p.y;
      const a = dx * dx + dy * dy;
      const b = p.x * dx + p.y * dy;
      const root = b * b - a * (p.x * p.x + p.y * p.y - r * r);
      if (a === 0 || root <= 0) return;
      const t0 = Math.max(0, (-b - Math.sqrt(root)) / a);
      const t1 = Math.min(1, (-b + Math.sqrt(root)) / a);
      if (t1 - t0 < 1e-9) return;
      pieces.push({ x: p.x + dx * t0, y: p.y + dy * t0, ex: p.x + dx * t1, ey: p.y + dy * t1, side: p.side });
    });
    const result = [];
    const arc = (from, sweep) => {
      const steps = Math.max(1, Math.ceil(sweep / ARC_STEP));
      for (let k = 0; k < steps; k++) {
        const angle = from + (sweep * k) / steps;
        result.push({ x: r * Math.cos(angle), y: r * Math.sin(angle), side: OPEN_SPACE });
      }
    };
    if (!pieces.length) arc(0, 2 * Math.PI);
    pieces.forEach((piece, i) => {
      const next = pieces[(i + 1) % pieces.length];
      result.push(piece);
      if (Math.hypot(next.x - piece.ex, next.y - piece.ey) < 1e-6) return;
      const from = Math.atan2(piece.ey, piece.ex);
      const sweep = Math.atan2(next.y, next.x) - from;
      arc(from, sweep > 0 ? sweep : sweep + 2 * Math.PI);
    });
    return result;
  }

  // The cells of all systems: verts (flat x, y), and per system rings (corners, counterclockwise) and sides
  // (what is across the edge from each corner to the next: a system or OPEN_SPACE).
  function buildTerritory(xs, ys, lanes) {
    const n = xs.length;
    const radius = territoryRadius(xs, ys, lanes);
    const buckets = new Map(); // squares of 2 * radius -> systems
    const bucketOf = (i, dx, dy) =>
      `${Math.floor(xs[i] / (2 * radius)) + dx},${Math.floor(ys[i] / (2 * radius)) + dy}`;
    for (let i = 0; i < n; i++) {
      const key = bucketOf(i, 0, 0);
      if (!buckets.has(key)) buckets.set(key, []);
      buckets.get(key).push(i);
    }

    const corners = cornerIndex();
    const rings = [];
    const sides = [];
    for (let i = 0; i < n; i++) {
      const near = [];
      for (let dx = -1; dx <= 1; dx++) {
        for (let dy = -1; dy <= 1; dy++) {
          for (const j of buckets.get(bucketOf(i, dx, dy)) || []) {
            const d = Math.hypot(xs[j] - xs[i], ys[j] - ys[i]);
            if (j !== i && d < 2 * radius) near.push([d, j]);
          }
        }
      }
      near.sort((a, b) => a[0] - b[0]);
      const ring = [];
      const side = [];
      rings.push(ring);
      sides.push(side);
      if (near.some(([d, j]) => d === 0 && j < i)) continue; // the first system at this place has the cell

      const s = 1.5 * radius;
      let polygon = [[-s, -s], [s, -s], [s, s], [-s, s]].map(([x, y]) => ({ x, y, side: OPEN_SPACE }));
      for (const [d, j] of near) {
        if (d > 0) polygon = cutTowards(polygon, xs[j] - xs[i], ys[j] - ys[i], j);
      }
      for (const p of cutToDisc(polygon, radius)) {
        const v = corners.id(xs[i] + p.x, ys[i] + p.y);
        if (ring.length && ring[ring.length - 1] === v) {
          side[side.length - 1] = p.side; // an edge without length
          continue;
        }
        ring.push(v);
        side.push(p.side);
      }
      if (ring.length > 1 && ring[0] === ring[ring.length - 1]) {
        ring.pop();
        side.pop();
      }
    }
    return { radius, xs, ys, verts: corners.verts, rings, sides, systemAt: nearestSystemRaster(xs, ys, radius) };
  }

  // A function that gives the system whose territory has a point, or -1.
  function nearestSystemRaster(xs, ys, radius) {
    const n = xs.length;
    if (!n) return () => -1;
    const step = radius / RASTER_STEPS;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (let i = 0; i < n; i++) {
      minX = Math.min(minX, xs[i] - radius);
      maxX = Math.max(maxX, xs[i] + radius);
      minY = Math.min(minY, ys[i] - radius);
      maxY = Math.max(maxY, ys[i] + radius);
    }
    const width = Math.ceil((maxX - minX) / step) + 1;
    const height = Math.ceil((maxY - minY) / step) + 1;
    const nearest = new Int32Array(width * height).fill(-1);
    const distance = new Float32Array(width * height).fill(radius * radius);
    for (let i = 0; i < n; i++) {
      const gx = Math.floor((xs[i] - minX) / step);
      const gy = Math.floor((ys[i] - minY) / step);
      for (let y = Math.max(0, gy - RASTER_STEPS); y <= Math.min(height - 1, gy + RASTER_STEPS); y++) {
        for (let x = Math.max(0, gx - RASTER_STEPS); x <= Math.min(width - 1, gx + RASTER_STEPS); x++) {
          const d = (minX + (x + 0.5) * step - xs[i]) ** 2 + (minY + (y + 0.5) * step - ys[i]) ** 2;
          if (d >= distance[y * width + x]) continue;
          distance[y * width + x] = d;
          nearest[y * width + x] = i;
        }
      }
    }
    return (x, y) => {
      const gx = Math.floor((x - minX) / step);
      const gy = Math.floor((y - minY) / step);
      return gx < 0 || gy < 0 || gx >= width || gy >= height ? -1 : nearest[gy * width + gx];
    };
  }

  // ---------------------------------------------------------------- the outlines of the countries

  // Per country its systems and the edges of its cells that are a border, as flat triples (corner, corner,
  // country on the other side or OPEN_SPACE). owner: the country index per system.
  function countryBorders(territory, owner, countryCount) {
    const countries = Array.from({ length: countryCount }, () => ({ systems: [], edges: [] }));
    for (let i = 0; i < owner.length; i++) {
      if (owner[i] === UNCLAIMED) continue;
      const { systems, edges } = countries[owner[i]];
      systems.push(i);
      const ring = territory.rings[i];
      const sides = territory.sides[i];
      for (let k = 0; k < ring.length; k++) {
        const across = sides[k] === OPEN_SPACE ? OPEN_SPACE : owner[sides[k]];
        if (across !== owner[i]) edges.push(ring[k], ring[(k + 1) % ring.length], across);
      }
    }
    return countries;
  }

  // Joins border edges into closed loops: counterclockwise around territory, clockwise around holes.
  // sides[k] is across the edge that starts at corner k.
  function chainEdges(edges) {
    const byStart = new Map();
    for (let e = 0; e < edges.length; e += 3) {
      if (!byStart.has(edges[e])) byStart.set(edges[e], []);
      byStart.get(edges[e]).push(e);
    }
    const loops = [];
    for (let first = 0; first < edges.length; first += 3) {
      const loop = { corners: [], sides: [] };
      let e = byStart.get(edges[first]).includes(first) ? first : undefined;
      while (e !== undefined) {
        const open = byStart.get(edges[e]);
        open.splice(open.indexOf(e), 1);
        loop.corners.push(edges[e]);
        loop.sides.push(edges[e + 2]);
        if (edges[e + 1] === edges[first]) break;
        e = (byStart.get(edges[e + 1]) || [])[0];
      }
      if (loop.corners.length > 2) loops.push(loop);
    }
    return loops;
  }

  function signedArea(points) {
    let sum = 0;
    for (let i = 0; i < points.length; i += 2) {
      const k = (i + 2) % points.length;
      sum += points[i] * points[k + 1] - points[k] * points[i + 1];
    }
    return sum / 2;
  }

  // Relaxes a loop into a soft curve (flat x, y). Corners where the neighbour changes stay in place, and no
  // step depends on the direction, so that two countries get the same line for their common border.
  function smoothLoop(territory, { corners, sides }) {
    const { verts, radius } = territory;
    const known = (side) => (side === OPEN_SPACE ? UNCLAIMED : side);
    const count = corners.length;
    let points = [];
    const pinned = [];
    for (let i = 0; i < count; i++) {
      const [x, y] = [verts[2 * corners[i]], verts[2 * corners[i] + 1]];
      const next = corners[(i + 1) % count];
      const [dx, dy] = [verts[2 * next] - x, verts[2 * next + 1] - y];
      const steps = Math.max(1, Math.ceil(Math.hypot(dx, dy) / (0.2 * radius) - 1e-6));
      for (let k = 0; k < steps; k++) {
        points.push(x + (dx * k) / steps, y + (dy * k) / steps);
        pinned.push(k === 0 && known(sides[(i + count - 1) % count]) !== known(sides[i]));
      }
    }
    const size = points.length;
    let other = new Array(size);
    for (let round = 0; round < 12; round++) {
      for (let i = 0; i < size; i += 2) {
        const before = (i + size - 2) % size;
        const after = (i + 2) % size;
        const isPinned = pinned[i / 2];
        other[i] = isPinned ? points[i] : 0.5 * points[i] + 0.25 * (points[before] + points[after]);
        other[i + 1] = isPinned ? points[i + 1] : 0.5 * points[i + 1] + 0.25 * (points[before + 1] + points[after + 1]);
      }
      [points, other] = [other, points];
    }
    return points;
  }

  // The outline of a country, as smooth closed loops of flat x, y.
  function countryOutline(territory, edges) {
    const smallGap = 3 * territory.radius * territory.radius;
    const loops = [];
    for (const loop of chainEdges(edges)) {
      const area = signedArea(loop.corners.flatMap((v) => [territory.verts[2 * v], territory.verts[2 * v + 1]]));
      // small gaps without a system belong to the country around them
      if (area < 0 && -area < smallGap && loop.sides.every((side) => side === OPEN_SPACE)) continue;
      loops.push(smoothLoop(territory, loop));
    }
    return loops;
  }

  // The connected parts of a country (lists of systems), the largest first.
  function connectedParts(territory, systems) {
    const left = new Set(systems);
    const parts = [];
    for (const start of systems) {
      if (!left.delete(start)) continue;
      const part = [start];
      for (let k = 0; k < part.length; k++) {
        for (const side of territory.sides[part[k]]) {
          if (left.delete(side)) part.push(side);
        }
      }
      parts.push(part);
    }
    return parts.sort((a, b) => b.length - a.length);
  }

  // ---------------------------------------------------------------- the names of the countries
  const LINE_HEIGHT = 1.12;
  const SLICES = 9;

  // The places of a country's name on its territory, each a list of letters {ch, x, y, angle, size} of the same
  // size. It is in map units, so a name fits its territory at every zoom. measure gives the width of a text in em.
  function layoutCountryName(territory, name, systems, measure) {
    const [main, ...others] = connectedParts(territory, systems).filter((part) =>
      part.some((i) => territory.rings[i].length)
    );
    if (!main || !name) return [];
    const owned = new Set(systems);
    const large = others.filter((part) => part.length >= Math.max(4, main.length * 0.4));
    return [
      layoutName(territory, owned, main, name, measure, 1),
      ...large.map((part) => layoutName(territory, owned, part, name, measure, 0.8)),
    ];
  }

  // The direction in which a set of points is longest, almost level for round ones.
  function longAxis(points, mx, my) {
    let sxx = 0, syy = 0, sxy = 0;
    for (const [x, y] of points) {
      sxx += (x - mx) ** 2;
      syy += (y - my) ** 2;
      sxy += (x - mx) * (y - my);
    }
    const spread = Math.sqrt((sxx - syy) ** 2 + 4 * sxy * sxy) / (sxx + syy + 1e-9);
    return clamp(0.5 * Math.atan2(2 * sxy, sxx - syy) * Math.min(1, spread / 0.25), -1.1, 1.1);
  }

  // Puts a name on a gentle curve through the middle of a part of a country, letter by letter.
  function layoutName(territory, owned, part, name, measure, weight) {
    const { xs, ys, verts, radius } = territory;
    const points = part.flatMap((i) => territory.rings[i].map((v) => [verts[2 * v], verts[2 * v + 1]]));
    const mx = points.reduce((sum, p) => sum + p[0], 0) / points.length;
    const my = points.reduce((sum, p) => sum + p[1], 0) / points.length;
    const theta = longAxis(points, mx, my);
    const [cos, sin] = [Math.cos(theta), Math.sin(theta)];
    // u runs along the axis, v across it
    const toAxis = (x, y) => [(x - mx) * cos + (y - my) * sin, (y - my) * cos - (x - mx) * sin];

    const across = points.map(([x, y]) => toAxis(x, y));
    const uMin = Math.min(...across.map((p) => p[0]));
    const width = Math.max(Math.max(...across.map((p) => p[0])) - uMin, 1e-6) / SLICES;
    let slices = Array.from({ length: SLICES }, (_, k) => ({ u: uMin + (k + 0.5) * width, lo: Infinity, hi: -Infinity }));
    for (const [u, v] of across) {
      const slice = slices[Math.min(SLICES - 1, Math.floor((u - uMin) / width))];
      slice.lo = Math.min(slice.lo, v);
      slice.hi = Math.max(slice.hi, v);
    }
    const thickest = Math.max(...slices.map((s) => s.hi - s.lo));
    slices = slices.filter((s) => s.hi - s.lo >= 0.45 * thickest);
    const from = slices[0].u - width / 2;
    const to = slices[slices.length - 1].u + width / 2;
    const length = to - from;
    const thickness = slices.reduce((sum, s) => sum + s.hi - s.lo, 0) / slices.length;

    // the curve v = a u^2 + b u + c, neither bent nor steep enough to make the name hard to read
    let [a, b, c] = fitParabola(slices.map((s) => [s.u, (s.lo + s.hi) / 2]));
    const maxBend = (0.35 * thickness) / (length / 2) ** 2;
    a = clamp(a, -maxBend, maxBend);
    b = Math.tan(clamp(Math.atan(b), Math.max(-1.2 - theta, -1.4), Math.min(1.2 - theta, 1.4)));
    const curve = (u) => a * u * u + b * u + c;

    const lines = chooseLines(name.toUpperCase(), length, thickness, radius, measure, weight);
    // calls back with the place of each letter, until that returns false
    const everyLetter = (size, middle, offset, callback) =>
      lines.rows.every((row, k) => {
        const shift = ((lines.rows.length - 1) / 2 - k) * LINE_HEIGHT * size + offset;
        let u = middle - (row.em * size) / 2;
        return row.chars.every((ch, i) => {
          const t = u + (row.widths[i] * size) / 2;
          const v = curve(t) + shift;
          u += (row.widths[i] + lines.spacing) * size;
          return callback(mx + cos * t - sin * v, my + sin * t + cos * v, theta + Math.atan(2 * a * t + b), ch);
        });
      });
    const place = (size, middle, offset) => {
      const letters = [];
      everyLetter(size, middle, offset, (x, y, angle, ch) => letters.push({ ch, x, y, angle, size }));
      return letters;
    };
    const allowed = 0.03 * 3 * lines.rows.reduce((sum, row) => sum + row.chars.length, 0);
    const fits = (size, middle, offset) => {
      let outside = 0;
      const isInside = (x, y) => owned.has(territory.systemAt(x, y)) || ++outside <= allowed;
      return everyLetter(size, middle, offset, (x, y, angle) => {
        const [nx, ny] = [-0.6 * size * Math.sin(angle), 0.6 * size * Math.cos(angle)];
        return isInside(x, y) && isInside(x - nx, y - ny) && isInside(x + nx, y + ny);
      });
    };

    // The slices are optimistic for ragged shapes. So try places along the curve and at systems: at each, the
    // name shrinks until its letters are inside. The largest name wins, with a preference for the middle.
    const center = (from + to) / 2;
    const places = [[center, curve(center)], ...slices.map((s) => [s.u, (s.lo + s.hi) / 2])];
    const stride = Math.max(1, Math.floor(part.length / 30));
    for (let k = 0; k < part.length; k += stride) places.push(toAxis(xs[part[k]], ys[part[k]]));
    let best = null;
    for (const [u, v] of places) {
      const preference = 1 - 0.15 * Math.min(1, Math.abs(u - center) / (length / 2 + 1e-6));
      let size = lines.size;
      for (let attempt = 0; attempt < 10 && !(best && size * preference <= best.score); attempt++) {
        if (fits(size, u, v - curve(u))) {
          best = { size, u, offset: v - curve(u), score: size * preference };
          break;
        }
        size *= 0.88;
      }
    }
    return best ? place(best.size, best.u, best.offset) : place(0.28 * lines.size, center, 0);
  }

  // One or two rows, and the letter spacing, that allow the largest name.
  function chooseLines(text, length, thickness, radius, measure, weight) {
    const makeRow = (str, spacing) => {
      const chars = Array.from(str);
      const widths = chars.map(measure);
      return { chars, widths, em: widths.reduce((sum, w) => sum + w, 0) + spacing * (chars.length - 1) };
    };
    const texts = [[text]];
    const words = text.split(" ");
    if (words.length > 1) {
      const splits = words.slice(1).map((_, i) => [words.slice(0, i + 1).join(" "), words.slice(i + 1).join(" ")]);
      const unevenness = ([first, second]) => Math.abs(first.length - second.length);
      texts.push(splits.reduce((x, y) => (unevenness(y) < unevenness(x) ? y : x)));
    }
    let best = null;
    for (const spacing of [0.28, 0.16, 0.06]) {
      for (const parts of texts) {
        const rows = parts.map((part) => makeRow(part, spacing));
        const em = Math.max(...rows.map((row) => row.em));
        const height = 0.9 * (1 + LINE_HEIGHT * (rows.length - 1));
        const size = Math.min((0.74 * length) / em, (0.4 * thickness) / height, 1.7 * radius * weight);
        const score = size * (rows.length > 1 ? 0.8 : 1);
        if (!best || score > best.score) best = { rows, spacing, size, score };
      }
    }
    best.size = Math.max(best.size, 0.12 * radius);
    return best;
  }

  // Least squares fit of a u^2 + b u + c, a level line for less than three points.
  function fitParabola(points) {
    const mean = points.reduce((sum, p) => sum + p[1], 0) / points.length;
    if (points.length < 3) return [0, 0, mean];
    const s = [0, 0, 0, 0, 0];
    const t = [0, 0, 0];
    for (const [u, v] of points) {
      for (let k = 0; k < 5; k++) s[k] += u ** k;
      for (let k = 0; k < 3; k++) t[k] += v * u ** k;
    }
    const rows = [[s[4], s[3], s[2]], [s[3], s[2], s[1]], [s[2], s[1], s[0]]];
    const right = [t[2], t[1], t[0]];
    const det = (m) =>
      m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) -
      m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) +
      m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    const whole = det(rows);
    if (Math.abs(whole) < 1e-9) return [0, 0, mean];
    return [0, 1, 2].map((col) => det(rows.map((row, i) => row.map((v, j) => (j === col ? right[i] : v)))) / whole);
  }

  const geometry = {
    OPEN_SPACE,
    UNCLAIMED,
    buildTerritory,
    countryBorders,
    countryOutline,
    connectedParts,
    layoutCountryName,
    signedArea,
  };
  if (typeof module === "object") module.exports = geometry;
  else window.galaxyGeometry = geometry;
})();
