/* The system panel of the galaxy map: a drawing of a system and a list of what is in it, at the date of the map.
 *
 * The details come from system_payload.py, one request per system. The drawing is a picture that is painted when
 * something changes; only the stars and the lights of the starbase move on top of it, and only while the window
 * has the focus. Defines window.galaxySystem.
 */
(function () {
  "use strict";

  const art = window.galaxyArt;
  const FONT = "'Segoe UI', system-ui, 'Helvetica Neue', Arial, sans-serif";
  const TILT = 0.62; // the systems are seen from the side, like in the game
  const FRAME_TIME = 100; // ms

  const isStar = (planetClass) => /_star$|^pc_(pulsar|black_hole)$/.test(planetClass);
  const isAsteroid = (planetClass) => /asteroid/.test(planetClass);
  const starOf = (planetClass) => art.STARS[planetClass.replace(/^pc_|_star$/g, "")] || art.STARS.g;

  // How planets look: the color of the ground, that of the spots on it, and whether these are bands or lights.
  const LOOKS = {
    continental: [[52, 98, 150], [96, 138, 78]],
    ocean: [[38, 92, 158], [88, 146, 150]],
    tropical: [[46, 104, 132], [62, 128, 62]],
    gaia: [[56, 128, 150], [110, 170, 96]],
    savannah: [[132, 118, 70], [98, 116, 62]],
    desert: [[190, 150, 96], [156, 112, 70]],
    arid: [[168, 112, 74], [128, 84, 58]],
    tundra: [[120, 128, 118], [92, 106, 96]],
    arctic: [[176, 196, 214], [214, 226, 236]],
    alpine: [[132, 148, 160], [212, 220, 228]],
    volcanic: [[92, 62, 54], [226, 116, 52]],
    molten: [[84, 48, 40], [236, 112, 48]],
    barren: [[132, 116, 100], [98, 86, 76]],
    barren_cold: [[126, 132, 142], [92, 98, 110]],
    frozen: [[168, 192, 214], [208, 222, 236]],
    toxic: [[146, 152, 76], [110, 128, 58]],
    nuked: [[122, 98, 78], [176, 118, 64]],
    shrouded: [[104, 74, 148], [156, 104, 190]],
    gas_giant: [[186, 152, 112], [144, 106, 78], "bands"],
    city: [[78, 84, 98], [250, 206, 130], "lights"],
    relic: [[104, 98, 88], [228, 186, 122], "lights"],
    machine: [[70, 86, 88], [120, 220, 200], "lights"],
    hive: [[116, 88, 74], [186, 128, 84]],
    shielded: [[84, 110, 160], [140, 176, 230]],
    asteroid: [[128, 118, 108], [92, 84, 76]],
  };
  // The other gas giants, so that not all of them are the same
  const GAS_COLORS = [LOOKS.gas_giant, [[122, 150, 178], [92, 118, 152], "bands"], [[176, 126, 104], [206, 168, 136], "bands"], [[124, 156, 146], [90, 126, 124], "bands"]];
  function lookOf(planetClass, seed) {
    const name = planetClass.replace(/^pc_/, "");
    if (name === "gas_giant") return GAS_COLORS[seed % GAS_COLORS.length];
    if (LOOKS[name]) return LOOKS[name];
    if (isAsteroid(name)) return LOOKS.asteroid;
    const similar = Object.keys(LOOKS).find((key) => name.includes(key));
    return LOOKS[similar] || LOOKS.barren;
  }

  const rgb = ([r, g, b], a = 1) => `rgba(${r},${g},${b},${a})`;
  const STATION_COLORS = { mining_station: [240, 190, 105], research_station: [120, 195, 250], observation_station: [150, 220, 160] };
  const STRUCTURE_COLOR = [140, 225, 205];
  const METAL = [150, 162, 178];

  function disc(ctx, x, y, r) {
    ctx.beginPath();
    ctx.arc(x, y, r, 0, 2 * Math.PI);
  }

  // A planet lit from the direction (lx, ly) of the star
  function paintPlanet(ctx, planet, x, y, r, lx, ly) {
    const seed = art.hashText(`${planet.id}${planet.name}`);
    const random = art.randomNumbers(seed);
    const [ground, spots, pattern] = lookOf(planet.planetClass, seed);
    ctx.save();
    disc(ctx, x, y, r);
    ctx.clip();
    ctx.fillStyle = rgb(ground);
    ctx.fillRect(x - r, y - r, 2 * r, 2 * r);
    ctx.fillStyle = rgb(spots, pattern === "lights" ? 0.95 : 0.75);
    if (pattern === "bands") {
      for (let k = -3; k <= 3; k++) ctx.fillRect(x - r, y + (k + 0.4 * random()) * 0.3 * r, 2 * r, (0.08 + 0.1 * random()) * r);
    } else {
      const [count, size] = pattern === "lights" ? [14, 0.07] : [7, 0.3];
      for (let k = 0; k < count; k++) {
        ctx.beginPath();
        const [w, h] = [size * (0.6 + random()) * r, size * (0.5 + 0.7 * random()) * r];
        ctx.ellipse(x + (2 * random() - 1) * r, y + (2 * random() - 1) * r, w, h, 3 * random(), 0, 2 * Math.PI);
        ctx.fill();
      }
    }
    const shade = ctx.createRadialGradient(x + 0.55 * r * lx, y + 0.55 * r * ly, 0.2 * r, x + 0.3 * r * lx, y + 0.3 * r * ly, 1.45 * r);
    shade.addColorStop(0, "rgba(255,250,235,0.26)");
    shade.addColorStop(0.35, "rgba(5,8,18,0)");
    shade.addColorStop(1, "rgba(5,8,18,0.93)");
    ctx.fillStyle = shade;
    ctx.fillRect(x - r, y - r, 2 * r, 2 * r);
    ctx.restore();
  }

  function paintHabitat(ctx, x, y, r) {
    ctx.strokeStyle = rgb(METAL, 0.95);
    ctx.lineWidth = Math.max(1, 0.28 * r);
    disc(ctx, x, y, r);
    ctx.stroke();
    ctx.fillStyle = rgb([255, 214, 140], 0.9);
    disc(ctx, x, y, 0.38 * r);
    ctx.fill();
  }

  // ---------------------------------------------------------------- the drawing
  // Where everything is, in pixels. `bodies` are the planets and stars that exist, in the order of the payload.
  function layOut({ planets, objects }, days, width, height) {
    const exists = (thing) => (thing.start === null || thing.start <= days) && (thing.end === null || thing.end > days);
    const unit = Math.min(Math.max(Math.min(width / 390, height / 250), 0.8), 2.4);
    const current = objects.filter(exists);
    const isThere = (planet) => planet.created === null || planet.created <= days;
    const reach = Math.max(60, ...planets.filter(isThere).map((p) => Math.hypot(p.x, p.y)));
    const [rx, ry] = [width / 2 - 22 * unit, (height / 2 - 20 * unit) / TILT];
    const extent = Math.min(rx, ry * 1.25);
    // the inner orbits get more room than they have
    const distance = (r) => extent * Math.pow(r / reach, 0.72);
    const place = (x, y) => {
      const r = Math.hypot(x, y);
      const k = r > 0 ? distance(r) / r : 0;
      return { x: width / 2 + k * x, y: height / 2 - TILT * k * y };
    };
    const bodies = new Map();
    planets.forEach((planet, index) => {
      if (!isThere(planet)) return;
      const { planetClass, size, x, y } = planet;
      let r = (2.1 + 0.115 * size) * unit;
      let kind = "planet";
      if (isStar(planetClass)) [kind, r] = ["star", (3.4 + 0.17 * size) * unit];
      else if (isAsteroid(planetClass)) [kind, r] = ["asteroid", 1.5 * unit];
      else if (/ringworld|shattered_ring/.test(planetClass)) [kind, r] = ["ring", 5 * unit];
      else if (/habitat|_ark$/.test(planetClass)) [kind, r] = ["habitat", 3.6 * unit];
      else if (planetClass === "pc_gas_giant") r = (2.6 + 0.15 * size) * unit;
      bodies.set(index, { index, planet, kind, r, orbit: Math.hypot(x, y), ...place(x, y) });
    });
    // what is close to a star is not in front of it
    const stars = [...bodies.values()].filter(({ kind }) => kind === "star");
    const moveOffStars = (thing) => {
      for (const star of stars) {
        const [dx, dy] = [thing.x - star.x, thing.y - star.y];
        const needed = star.r + thing.r + 3 * unit;
        const d = Math.hypot(dx, dy);
        if (d >= needed) continue;
        thing.x = star.x + (d ? dx / d : 0.7) * needed;
        thing.y = star.y + (d ? dy / d : 0.7) * needed;
      }
    };
    for (const body of bodies.values()) if (body.kind === "planet" || body.kind === "habitat") moveOffStars(body);
    // moons are next to their planets, one after the other
    const moonCount = new Map();
    for (const body of bodies.values()) {
      const parent = bodies.get(body.planet.moonOf);
      if (!parent) continue;
      const rank = moonCount.get(parent.index) || 0;
      moonCount.set(parent.index, rank + 1);
      if (body.kind === "planet") body.r = Math.min(body.r, 0.55 * parent.r + 0.8 * unit);
      const angle = Math.atan2(body.planet.y - parent.planet.y, body.planet.x - parent.planet.x);
      const gap = parent.r + body.r + (2.5 + 5 * rank) * unit;
      Object.assign(body, { parent, gap, x: parent.x + gap * Math.cos(angle), y: parent.y - TILT * gap * Math.sin(angle) });
    }
    const marks = [];
    for (const object of current) {
      const body = bodies.get(object.planet);
      if (object.kind === "station") {
        if (body) marks.push({ object, r: 2.3 * unit, x: body.x + 0.8 * body.r + 1.5 * unit, y: body.y - 0.8 * body.r - 1.5 * unit });
      } else if (!/^habitat/.test(object.type)) { // habitats are among the planets
        const { x, y } = body || place(object.x, object.y);
        marks.push({ object, r: (object.kind === "starbase" ? 5 : 4.5) * unit, x, y, body });
      }
    }
    for (const mark of marks) if (mark.object.kind === "starbase") moveOffStars(mark);
    return { width, height, unit, bodies: [...bodies.values()], marks, distance, days };
  }

  function paintOrbits(ctx, { width, height, bodies, distance, unit }) {
    const [cx, cy] = [width / 2, height / 2];
    const orbits = new Map(); // radius -> its bodies
    for (const body of bodies) {
      if (body.parent || body.orbit < 1) continue;
      const key = Math.round(body.orbit);
      orbits.set(key, [...(orbits.get(key) || []), body]);
    }
    const random = art.randomNumbers(7);
    for (const [radius, onOrbit] of orbits) {
      const r = distance(radius);
      if (onOrbit.filter(({ kind }) => kind === "asteroid").length > 2) {
        ctx.fillStyle = "rgb(168,156,140)";
        for (let k = 0; k < 2.2 * r; k++) {
          const angle = 2 * Math.PI * random();
          const at = r + (random() + random() - 1) * 7 * unit;
          const size = (0.5 + 0.8 * random()) * unit;
          ctx.globalAlpha = 0.12 + 0.3 * random();
          ctx.fillRect(cx + at * Math.cos(angle), cy + TILT * at * Math.sin(angle), size, size);
        }
        ctx.globalAlpha = 1;
        continue;
      }
      ctx.strokeStyle = "rgba(135,165,215,0.16)";
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.ellipse(cx, cy, r, TILT * r, 0, 0, 2 * Math.PI);
      ctx.stroke();
    }
  }

  // A part of a ring around the star, `half` radians to both sides of the direction of (x, y)
  function paintRingPart(ctx, { width, height, distance, unit }, { x, y }, half, color) {
    const r = distance(Math.hypot(x, y));
    const angle = Math.atan2(-y, x);
    ctx.lineCap = "butt";
    for (const [offset, lineWidth, light] of [[0, 6, 1], [0, 3, 1.6]]) {
      ctx.strokeStyle = rgb(color.map((v) => Math.min(255, Math.round(v * light))));
      ctx.lineWidth = lineWidth * unit;
      ctx.beginPath();
      ctx.ellipse(width / 2, height / 2 + offset, r, TILT * r, 0, angle - half, angle + half);
      ctx.stroke();
    }
  }

  function paintMark(ctx, scene, mark) {
    const { object, x, y, r } = mark;
    const { unit } = scene;
    if (object.kind === "station") {
      ctx.fillStyle = rgb(STATION_COLORS[object.type] || METAL);
      ctx.strokeStyle = "rgba(3,5,12,0.9)";
      ctx.lineWidth = unit;
      ctx.beginPath();
      for (const [dx, dy] of [[0, -r], [r, 0], [0, r], [-r, 0]]) ctx.lineTo(x + dx, y + dy);
      ctx.closePath();
      ctx.stroke();
      ctx.fill();
    } else if (object.kind === "starbase") {
      const size = 2 * r;
      ctx.drawImage(art.sprite("starbase", [205, 218, 236], size * scene.dpr), x - r, y - r, size, size);
    } else if (/^ring_world/.test(object.type) && !mark.body) {
      paintRingPart(ctx, scene, object, 0.72, /ruined/.test(object.type) ? [66, 70, 80] : [104, 116, 134]);
    } else if (/^dyson/.test(object.type)) {
      // many collectors around the star
      const star = scene.bodies.find(({ kind }) => kind === "star") || mark;
      ctx.fillStyle = rgb(STRUCTURE_COLOR, 0.9);
      for (let k = 0; k < 26; k++) {
        const angle = (2 * Math.PI * k) / 26;
        const at = star.r + (k % 2 ? 4 : 7) * unit;
        ctx.fillRect(star.x + at * Math.cos(angle) - 0.7 * unit, star.y + 0.8 * at * Math.sin(angle) - 0.7 * unit, 1.4 * unit, 1.4 * unit);
      }
    } else {
      const size = 2 * r + (mark.body ? 2 * mark.body.r : 0);
      ctx.drawImage(art.sprite("structure", STRUCTURE_COLOR, size * scene.dpr), x - size / 2, y - size / 2, size, size);
    }
  }

  // Everything that does not move
  function paintScene(ctx, scene, seed, color) {
    const { width, height, unit, bodies, marks } = scene;
    ctx.fillStyle = "#04060d";
    ctx.fillRect(0, 0, width, height);
    const random = art.randomNumbers(seed);
    ctx.fillStyle = "#fff";
    for (let k = 0; k < (width * height) / 1100; k++) {
      ctx.globalAlpha = 0.05 + 0.28 * random();
      const size = 0.6 + 0.6 * random();
      ctx.fillRect(width * random(), height * random(), size, size);
    }
    ctx.globalAlpha = 1;
    // the light of the stars
    ctx.globalCompositeOperation = "lighter";
    for (const { kind, planet, x, y, r } of bodies) {
      if (kind !== "star" || planet.planetClass === "pc_black_hole") continue;
      ctx.globalAlpha = 0.3;
      const size = 22 * r;
      ctx.drawImage(art.sprite("glow", starOf(planet.planetClass).color, size), x - size / 2, y - size / 2, size, size);
    }
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = "source-over";

    paintOrbits(ctx, scene);
    for (const { parent, gap, x, y } of bodies) {
      if (!parent) continue;
      ctx.strokeStyle = "rgba(135,165,215,0.13)";
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.ellipse(parent.x, parent.y, gap, TILT * gap, 0, 0, 2 * Math.PI);
      ctx.stroke();
    }
    for (const mark of marks) if (mark.object.kind === "megastructure") paintMark(ctx, scene, mark);
    const isBlackHole = bodies.some(({ planet }) => planet.planetClass === "pc_black_hole");
    for (const body of bodies) {
      const { kind, planet, x, y, r } = body;
      if (kind === "star") continue;
      if (kind === "ring") {
        paintRingPart(ctx, scene, planet, 0.24, /habitable|tech|city/.test(planet.planetClass) ? [92, 128, 120] : [84, 90, 102]);
        continue;
      }
      if (kind === "habitat") {
        paintHabitat(ctx, x, y, r);
        continue;
      }
      const d = Math.hypot(x - width / 2, y - height / 2) || 1;
      const light = isBlackHole ? 0.6 : 1;
      paintPlanet(ctx, planet, x, y, r, (light * (width / 2 - x)) / d, (light * (height / 2 - y)) / d);
      if (planet.planetClass === "pc_shielded") {
        ctx.strokeStyle = "rgba(140,190,255,0.7)";
        ctx.lineWidth = unit;
        disc(ctx, x, y, r + 2 * unit);
        ctx.stroke();
      }
    }
    for (const mark of marks) if (mark.object.kind !== "megastructure") paintMark(ctx, scene, mark);

    // colonies have a ring in the color of the owner, and the first claim to a name
    const taken = bodies.filter(({ parent }) => !parent).map(({ x, y, r }) => [x - r, y - r, x + r, y + r]);
    const isFree = (box) =>
      box[1] > 0 && box[3] < height && !taken.some((b) => b[0] < box[2] && box[0] < b[2] && b[1] < box[3] && box[1] < b[3]);
    const names = bodies
      .filter(({ kind }) => kind !== "asteroid")
      .map((body) => ({ body, rank: isColony(body.planet, scene.days) && color ? 3 : body.kind === "star" ? 2 : body.parent ? 0 : 1 }))
      .filter(({ rank }) => rank > 0)
      .sort((a, b) => b.rank - a.rank || b.body.r - a.body.r);
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.lineJoin = "round";
    for (const { body, rank } of names) {
      const { x, y, r, planet } = body;
      if (rank === 3) {
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.3 * unit;
        disc(ctx, x, y, r + 2.4 * unit);
        ctx.stroke();
      }
      const size = (rank === 3 ? 10.5 : 9.5) * Math.min(1.25, Math.max(1, unit));
      ctx.font = `${rank === 3 ? 600 : 400} ${size}px ${FONT}`;
      const w = ctx.measureText(planet.name).width / 2 + 2;
      const left = Math.min(Math.max(x, w), width - w);
      const boxAt = (at) => [left - w, at - 1, left + w, at + size + 1];
      // below it, or else above
      const top = [y + r + 4 * unit, y - r - 4 * unit - size].find((at) => isFree(boxAt(at)));
      if (top === undefined) continue;
      taken.push(boxAt(top));
      ctx.strokeStyle = "rgba(3,5,12,0.75)";
      ctx.lineWidth = 3;
      ctx.strokeText(planet.name, left, top);
      ctx.fillStyle = rank === 3 ? "rgba(235,240,248,0.95)" : "rgba(170,184,206,0.72)";
      ctx.fillText(planet.name, left, top);
    }
  }

  const isColony = (planet, days) => planet.colonized !== null && planet.colonized <= days;

  // The stars, and what moves; `time` in seconds
  function drawStars(ctx, { bodies, marks, unit, dpr }, time) {
    for (const { kind, planet, x, y, r, index } of bodies) {
      if (kind !== "star") continue;
      const draw = (name, color, size, opacity, angle = 0) => {
        ctx.globalAlpha = opacity;
        ctx.save();
        ctx.translate(x, y);
        ctx.rotate(angle);
        ctx.drawImage(art.sprite(name, color, size * dpr), -size / 2, -size / 2, size, size);
        ctx.restore();
      };
      if (planet.planetClass === "pc_black_hole") {
        draw("blackHole", "", 6.4 * r, 1);
        continue;
      }
      const star = starOf(planet.planetClass);
      const pulse = 0.5 + 0.5 * Math.sin(0.9 * time + 2.4 * index);
      ctx.globalCompositeOperation = "lighter";
      draw("glow", star.color, (6.2 + 0.5 * pulse) * r, 0.75);
      if (star.beam) draw("beam", star.bright, 9 * r, 0.55, 0.8 * time);
      if (star.flare) draw("flare", star.bright, 7 * r, 0.22 + 0.1 * pulse);
      ctx.globalCompositeOperation = "source-over";
      ctx.globalAlpha = 1;
      const surface = ctx.createRadialGradient(x, y, 0, x, y, r);
      surface.addColorStop(0, "#fff");
      surface.addColorStop(0.55, rgb(star.bright));
      surface.addColorStop(1, rgb(star.color));
      ctx.fillStyle = surface;
      disc(ctx, x, y, r);
      ctx.fill();
    }
    ctx.globalAlpha = Math.max(0, Math.sin(2.6 * time)) ** 4;
    ctx.fillStyle = "rgb(255,120,100)";
    for (const { object, x, y, r } of marks) {
      if (object.kind !== "starbase") continue;
      disc(ctx, x, y - 1.05 * r, 0.9 * unit);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
  }

  // ---------------------------------------------------------------- the panel
  // options: {historyUrl, systemUrl, labels, format, escapeHtml, daysToDate, onClose}
  function createPanel(panel, options) {
    const { labels, format, escapeHtml, daysToDate } = options;
    const part = (name) => panel.querySelector(`[data-part="${name}"]`);
    const canvas = part("drawing");
    const ctx = canvas.getContext("2d", { alpha: false });
    const picture = art.newCanvas(0, 0);
    const tooltip = part("tooltip");
    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    let system = null; // {id, name, ownerName, ownerId, color, facts}
    let details = null; // the payload
    let detailsText = null;
    let days = 0;
    let scene = null;
    let listKey = null; // what the list shows
    let highlighted = null; // index of a planet
    let timer = 0;

    const link = (query, text) => `<a class="textlink" href="${options.historyUrl}?${query}">${escapeHtml(text)}</a>`;
    const countText = (things) =>
      things.map(([name, count]) => escapeHtml(count > 1 ? `${count}× ${name}` : name)).join(", ");
    const withoutId = (name) => name.replace(/\s\(\d+\)$/, "");

    // ---- list
    // Returns whether there is anything else in the system than before.
    function renderList() {
      const { planets, objects } = details;
      const now = objects.filter((o) => (o.start === null || o.start <= days) && (o.end === null || o.end > days));
      const there = planets.map((p, index) => ({ ...p, index })).filter((p) => p.created === null || p.created <= days);
      const colonies = there.filter((p) => isColony(p, days) && system.color);
      const key = JSON.stringify([system, now.map((o) => objects.indexOf(o)), there.length, colonies.length]);
      if (key === listKey) return false;
      listKey = key;

      const section = (title, rows) => (rows.length ? `<h4>${escapeHtml(title)}</h4><ul>${rows.join("")}</ul>` : "");
      const line = (text) => (text ? `<span class="galaxy-system-line">${text}</span>` : "");
      // the same rows are shown once, with their number
      const group = (rows) => {
        const counts = new Map();
        for (const text of rows) counts.set(text, (counts.get(text) || 0) + 1);
        return [...counts].map(([text, count]) => (count > 1 ? text.replace("<b>", `<b>${count}× `) : text));
      };
      const row = (planet, title, ...lines) =>
        `<li${planet === null ? "" : ` data-planet="${planet}"`}><b>${title}</b>${lines.map(line).join("")}</li>`;
      const foreign = (object) => (withoutId(object.owner) === system.ownerName ? "" : ` · ${escapeHtml(withoutId(object.owner))}`);

      const starbases = now
        .filter(({ kind }) => kind === "starbase")
        .map((o) => row(null, escapeHtml(o.name) + foreign(o), countText(o.modules), countText(o.buildings)));
      const structures = now
        .filter(({ kind }) => kind === "megastructure")
        .map((o) => row(o.planet, escapeHtml(o.name) + foreign(o)));
      const about = (p) => `${escapeHtml(p.className)} · ${escapeHtml(format(labels.size, { num: p.size }))}`;
      const colonyRows = colonies.map((p) => {
        const list = (title, things) =>
          things && things.length
            ? `<details><summary>${escapeHtml(title)}: ${things.reduce((sum, [, count]) => sum + count, 0)}</summary>${countText(things)}</details>`
            : "";
        return row(
          p.index,
          link(`planet=${p.id}`, p.name),
          about(p),
          escapeHtml(format(labels.colonized, { date: daysToDate(p.colonized) })),
          list(labels.districts, p.districts),
          list(labels.buildings, p.buildings)
        );
      });
      const stations = new Map(now.filter(({ kind }) => kind === "station").map((o) => [o.planet, o]));
      const others = there.filter((p) => !colonies.includes(p));
      const used = (p) => stations.has(p.index) || p.deposits.length > 0;
      const planetRow = (p) => {
        const station = stations.get(p.index);
        const mark = station ? `<i class="galaxy-station" style="background: ${rgb(STATION_COLORS[station.type] || METAL)}"></i>` : "";
        return row(
          p.index,
          link(`planet=${p.id}`, p.name),
          isStar(p.planetClass) || isAsteroid(p.planetClass) ? escapeHtml(p.className) : about(p),
          mark + [station ? escapeHtml(station.name) : "", countText(p.deposits)].filter(Boolean).join(" · ")
        );
      };
      const rest = others.filter((p) => !used(p));
      const openRest = part("list").querySelector("details.galaxy-system-others")?.open ? " open" : "";
      part("list").innerHTML =
        section(labels.starbase, group(starbases)) +
        section(labels.megastructures, group(structures)) +
        section(labels.colonyList, colonyRows) +
        section(labels.resources, others.filter(used).map(planetRow)) +
        (rest.length
          ? `<details class="galaxy-system-others"${openRest}><summary>${escapeHtml(format(labels.others, { num: rest.length }))}</summary><ul>${rest.map(planetRow).join("")}</ul></details>`
          : "");
      part("note").hidden = !there.some((p) => (p.buildings || []).length || p.deposits.length);
      return true;
    }

    function renderHeader() {
      part("name").innerHTML = link(`system=${system.id}`, system.name);
      part("owner").innerHTML = system.color
        ? `<i style="background: ${system.color}"></i>${link(`country=${system.ownerId}`, system.ownerName)}`
        : escapeHtml(labels.unclaimed);
      part("facts").textContent = system.facts.join(" · ");
    }

    // ---- drawing
    function paint() {
      if (panel.hidden || !details) return;
      const { clientWidth: width, clientHeight: height } = canvas;
      if (!width || !height) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = picture.width = Math.round(width * dpr);
      canvas.height = picture.height = Math.round(height * dpr);
      scene = Object.assign(layOut(details, days, width, height), { dpr });
      const paintCtx = picture.getContext("2d", { alpha: false });
      paintCtx.setTransform(dpr, 0, 0, dpr, 0, 0);
      paintScene(paintCtx, scene, art.hashText(system.name), system.color);
      drawFrame();
    }

    function drawFrame() {
      if (!scene) return;
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.globalAlpha = 1;
      ctx.drawImage(picture, 0, 0);
      ctx.setTransform(scene.dpr, 0, 0, scene.dpr, 0, 0);
      drawStars(ctx, scene, reducedMotion.matches ? 0 : performance.now() / 1000);
      const body = scene.bodies.find(({ index }) => index === highlighted);
      if (!body) return;
      ctx.strokeStyle = "rgba(255,214,130,0.9)";
      ctx.lineWidth = 1.2;
      disc(ctx, body.x, body.y, body.r + 5 * scene.unit);
      ctx.stroke();
    }

    // Only while the window has the focus: otherwise the game has it most of the time.
    const isMoving = () =>
      scene &&
      !panel.hidden &&
      !document.hidden &&
      document.hasFocus() &&
      !reducedMotion.matches &&
      (!options.animate || options.animate());
    function animate() {
      clearTimeout(timer);
      if (!isMoving()) return;
      timer = setTimeout(() => requestAnimationFrame(() => {
        if (!isMoving()) return;
        drawFrame();
        animate();
      }), FRAME_TIME - 8);
    }
    window.addEventListener("focus", animate);
    document.addEventListener("visibilitychange", animate);
    reducedMotion.addEventListener("change", animate);
    new ResizeObserver(() => {
      paint();
      animate();
    }).observe(canvas);

    function highlight(index) {
      if (index === highlighted) return;
      highlighted = index;
      for (const li of part("list").querySelectorAll("li.is-highlighted")) li.classList.remove("is-highlighted");
      if (index !== null) part("list").querySelector(`li[data-planet="${index}"]`)?.classList.add("is-highlighted");
      drawFrame();
    }

    canvas.addEventListener("pointermove", ({ offsetX, offsetY }) => {
      if (!scene) return;
      const near = ({ x, y, r }) => Math.hypot(x - offsetX, y - offsetY) - Math.max(r, 4);
      const closest = (things) => things.reduce((best, thing) => (best && near(best) <= near(thing) ? best : thing), null);
      const mark = closest(scene.marks.filter(({ object }) => object.kind !== "station"));
      const body = closest(scene.bodies);
      const lines = [];
      if (body && near(body) < 4) {
        lines.push(body.planet.name, body.planet.className);
        for (const { object } of scene.marks) if (object.planet === body.index) lines.push(object.name);
      } else if (mark && near(mark) < 4) {
        lines.push(mark.object.name);
      }
      highlight(lines.length > 1 ? body.index : null);
      tooltip.hidden = !lines.length;
      if (!lines.length) return;
      tooltip.textContent = lines.join("\n");
      tooltip.style.left = `${Math.max(0, Math.min(offsetX + 12, scene.width - tooltip.offsetWidth - 4))}px`;
      tooltip.style.top = `${Math.max(0, Math.min(offsetY + 12, scene.height - tooltip.offsetHeight - 4))}px`;
    });
    canvas.addEventListener("pointerleave", () => {
      tooltip.hidden = true;
      highlight(null);
    });
    part("list").addEventListener("pointerover", (e) => {
      const row = e.target.closest("li[data-planet]");
      highlight(row ? Number(row.dataset.planet) : null);
    });
    part("list").addEventListener("pointerleave", () => highlight(null));

    // ---- state
    async function load() {
      const { id } = system;
      const isCurrent = () => system !== null && system.id === id;
      try {
        const response = await fetch(options.systemUrl.replace("/0.json", `/${id}.json`));
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const text = await response.text();
        if (!isCurrent()) return;
        part("message").hidden = true;
        if (details && text === detailsText) return;
        details = JSON.parse(text);
        detailsText = text;
        listKey = null;
        update();
      } catch (err) {
        console.error("The system failed to load", err);
        if (!isCurrent()) return;
        part("message").textContent = labels.systemFailed;
        part("message").hidden = false;
      }
    }

    function update() {
      if (!renderList()) return;
      paint();
      animate();
    }

    // Shows a system, see `system`; also to update the one on screen.
    function show(newSystem, newDays) {
      const isOther = system === null || system.id !== newSystem.id;
      system = newSystem;
      days = newDays;
      panel.hidden = false;
      renderHeader();
      if (isOther) {
        details = scene = highlighted = null;
        part("list").replaceChildren();
        part("note").hidden = part("message").hidden = true;
        part("body").scrollTop = 0;
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.fillStyle = "#04060d";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        load();
      } else if (details) {
        update();
      }
    }

    function close() {
      if (panel.hidden) return;
      panel.hidden = true;
      system = details = scene = null;
      art.freeCanvas(picture);
      options.onClose();
    }
    part("close").addEventListener("click", close);
    part("enlarge").addEventListener("click", () => {
      const isLarge = panel.classList.toggle("is-large");
      part("enlarge").setAttribute("aria-pressed", isLarge);
    });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !e.defaultPrevented) close();
    });

    return {
      show,
      close,
      reload: () => system && load(),
      setAnimated: () => {
        if (!scene) return;
        drawFrame();
        animate();
      },
    };
  }

  window.galaxySystem = { createPanel };
})();
