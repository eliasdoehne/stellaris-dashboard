/* Galaxy map renderer (Canvas2D).
 *
 * The whole map arrives as one cached JSON payload (see galaxy_payload.py for its layout). Everything that
 * depends on the selected date (who owns which system, borders, names of countries, colonies) is resolved
 * here, so moving the date slider needs no network request. The territories and the places of the names come
 * from galaxy_geometry.js, the pictures from galaxy_art.js.
 *
 * All of the map, with its background, is on one canvas, so that the timelapse export has it too. The export
 * draws the map from one date to another and encodes it with WebCodecs, or records it with a MediaRecorder
 * where that is missing.
 */
(function () {
  "use strict";

  const root = document.querySelector(".galaxy-page");
  if (!root) return;

  const cfg = JSON.parse(root.dataset.galaxyConfig);
  const { daysToDate, dateToDays, ownerAt, slowFrames, timelapseDays } = window.dashboardLogic; // logic.js
  const geometry = window.galaxyGeometry;
  const art = window.galaxyArt;
  const { STARS, mix } = art;

  // Translated texts from galaxy_map.html, with English fallbacks.
  const labels = Object.assign(
    {
      unclaimed: "Unclaimed",
      loadFailed: "Failed to load galaxy map.",
      systems: "Systems: %(num)s",
      colonies: "Colonies: %(num)s",
      capital: "Capital of %(country)s",
      stopRecording: "Stop and Save",
      wrongDates: "Start date must be before end date.",
      notSupported: "This browser cannot record videos.",
      systemFailed: "Failed to load the system.",
      starbase: "Starbase",
      megastructures: "Megastructures",
      resources: "Resources",
      size: "Size %(num)s",
      colonized: "Colonized: %(date)s",
      others: "Others: %(num)s",
    },
    cfg.labels || {}
  );

  // Fill the %(name)s placeholders of a translated message.
  function format(message, values) {
    return message.replace(/%\((\w+)\)s/g, (match, name) =>
      name in values ? values[name] : match
    );
  }

  function escapeHtml(text) {
    return String(text).replace(
      /[&<>"']/g,
      (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
    );
  }

  // ---------------------------------------------------------------- look
  const COUNTRY_FONT = "Bahnschrift, 'DIN Alternate', 'Segoe UI', 'Helvetica Neue', Arial, sans-serif";
  const SYSTEM_FONT = "'Segoe UI', system-ui, 'Helvetica Neue', Arial, sans-serif";
  const OUTLINE = "rgb(3,5,12)"; // around texts
  const LANE_COLOR = "rgba(110,205,235,0.15)";

  // The stars of the systems with several, as in the star classes of the game.
  const MULTIPLE_STARS = {
    binary_1: ["a", "pulsar"],
    binary_2: ["b", "neutron"],
    binary_3: ["m_giant", "b"],
    binary_4: ["m_giant", "f"],
    binary_5: ["b", "b"],
    binary_6: ["m", "g"],
    binary_7: ["k", "f"],
    binary_8: ["g", "f"],
    binary_9: ["a", "f"],
    binary_10: ["a", "t"],
    trinary_1: ["g", "m", "k"],
    trinary_2: ["b", "a", "f"],
    trinary_3: ["k", "f", "g"],
    trinary_4: ["b", "k", "t"],
    quaternary_1: ["f", "f", "f", "g"],
  };
  function starTypes(starClass) {
    const name = (starClass || "").replace(/^sc_(crisis_)?/, "").replace(/_star$/, "");
    return MULTIPLE_STARS[name] || [STARS[name] ? name : "g"];
  }
  const GATE_COLORS = { wormhole: [200, 130, 255], lgate: [120, 255, 200], gateway: [120, 200, 255] };

  // The zoom relative to the first view (dz, in powers of two) decides what is shown, so that it does not
  // depend on the size of the galaxy.
  const MIN_DZOOM = -1;
  const MAX_DZOOM = 3.6;
  const SYSTEM_NAMES_DZOOM = 0.7;
  const ICON_SIZE = 11; // px
  const ICON_COLORS = { colony: [150, 205, 160], structure: [140, 225, 205] };
  const PICK_RADIUS = 8; // px, forgiving hover/click target around the small dots
  const MIN_FRAME_TIME = 11; // ms: displays with 120 Hz and more get every second or third frame

  function rgb([r, g, b], a = 1) {
    return `rgba(${r},${g},${b},${a})`;
  }
  // Country colors that can be read against space: less saturated, and not too dark.
  function mapColor(color) {
    const light = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
    const muted = mix(color, [light, light, light], 0.22);
    return light < 70 ? mix(muted, [255, 255, 255], (70 - light) / 160) : muted;
  }
  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi);
  const isSame = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
  function smoothstep(from, to, v) {
    const t = clamp((v - from) / (to - from), 0, 1);
    return t * t * (3 - 2 * t);
  }

  // The width of a text in em.
  function measurer(weight, font) {
    const context = art.newCanvas(1, 1).getContext("2d");
    context.font = `${weight} 100px ${font}`;
    const widths = new Map();
    return (text) => {
      if (!widths.has(text)) widths.set(text, context.measureText(text).width / 100);
      return widths.get(text);
    };
  }
  const countryNameWidth = measurer(400, COUNTRY_FONT);
  const systemNameWidth = measurer(500, SYSTEM_FONT);

  const stage = root.querySelector(".galaxy-stage");
  const canvas = document.getElementById("galaxy-canvas");
  const ctx = canvas.getContext("2d", { alpha: false });
  const tooltip = document.getElementById("galaxy-tooltip");
  const loadingEl = document.getElementById("galaxy-loading");
  const dateLabel = document.getElementById("galaxy-date-label");
  const slider = document.getElementById("galaxy-date-slider");
  const panelEl = document.getElementById("galaxy-system");

  const EFFECTS_KEY = "galaxy.effects";
  let storedEffects = null;
  try {
    // the choice of the user, or else what this tab found out about the computer, see watchFrame
    storedEffects = localStorage.getItem(EFFECTS_KEY) || sessionStorage.getItem(EFFECTS_KEY);
  } catch (e) {}

  const options = {
    names: true,
    lanes: true,
    nebulae: true,
    effects: storedEffects !== "0",
  };

  // ---------------------------------------------------------------- data
  let map = null; // the payload
  let n = 0; // number of systems
  let sx = null; // Float64Array: system x
  let sy = null;
  let territory = null; // see galaxy_geometry.js
  let R = 20; // its radius, the unit for the sizes on the map
  let countryKeys = []; // country index -> in-game country key
  let countryInfo = []; // country index -> {name, id, and colors}
  let keyToIndex = new Map(); // in-game key -> country index
  let systemInfo = []; // {stars, bypass, isSpecial}
  const starLooks = new Map(); // type and scale -> what the pictures of such stars need, see starPicture
  let nebulae = []; // {name, x, y, radius, color, image}
  let haze = null; // these are painted once
  let dust = [];
  let dustPicture = null; // the dust as one picture, for the view of the whole galaxy
  let texturesReady = false;

  // per date
  let currentDays = 0;
  let ownerIdx = null; // Int32Array: country index per system, -1 unclaimed. Null for a new map.
  let shapes = []; // per country {systems, edges, countryName, path, box, names}, null without systems
  let shapesVersion = 0;
  let lanePaths = []; // Path2D per country (lanes whose ends share this owner)
  let otherLanes = null; // Path2D of the other lanes
  let icons = []; // names of the sprites after the name of a system
  let capitals = new Set(); // systems with the capital of their owner
  let latestDays = cfg.maxDate; // the end of the slider
  let selectedSystem = null; // database ID
  let selectedIndex = -1;

  // view: world point at the canvas centre, and pixels per world unit
  let view = { cx: 0, cy: 0, scale: 1 };
  let baseScale = 1;
  let vw = 0; // CSS pixel size of the canvas
  let vh = 0;
  let dpr = 1;
  let fitted = false;
  let backgroundStars = [];
  let drift = { x: 0, y: 0 }; // how far the map was dragged, moves the background stars

  // ---------------------------------------------------------------- per date
  // Returns whether the map looks different now.
  function applyDate(days) {
    currentDays = days;
    if (dateLabel) dateLabel.textContent = daysToDate(days);
    const owners = Int32Array.from(map.owners, (changes) => {
      const key = ownerAt(changes, days);
      return key === null ? geometry.UNCLAIMED : keyToIndex.get(key);
    });
    const hasSameOwners = ownerIdx && isSame(owners, ownerIdx);
    ownerIdx = owners;
    const newIcons = Array.from({ length: n }, (_, i) => systemIcons(i));
    const hasSameIcons = icons.length === n && icons.every((names, i) => isSame(names, newIcons[i]));
    icons = newIcons;
    if (!hasSameIcons) placedNames.key = null;
    if (hasSameOwners) return !hasSameIcons && options.names && dz() > SYSTEM_NAMES_DZOOM;

    // few countries change from one date to the next, the others keep their shape
    shapesVersion++;
    shapes = geometry.countryBorders(territory, ownerIdx, countryKeys.length).map(({ systems, edges }, c) => {
      const old = shapes[c];
      const countryName = countryInfo[c].name;
      if (old && old.countryName === countryName && isSame(old.systems, systems) && isSame(old.edges, edges)) return old;
      if (old) freeNames(old);
      if (!systems.length) return null;
      const path = new Path2D();
      const box = [Infinity, Infinity, -Infinity, -Infinity];
      for (const i of systems) {
        box[0] = Math.min(box[0], sx[i] - R);
        box[1] = Math.min(box[1], sy[i] - R);
        box[2] = Math.max(box[2], sx[i] + R);
        box[3] = Math.max(box[3], sy[i] + R);
      }
      for (const loop of geometry.countryOutline(territory, edges)) {
        path.moveTo(loop[0], loop[1]);
        for (let k = 2; k < loop.length; k += 2) path.lineTo(loop[k], loop[k + 1]);
        path.closePath();
      }
      const names = geometry.layoutCountryName(territory, countryName, systems, countryNameWidth);
      return { systems, edges, countryName, path, box, names: names.map(placeName) };
    });

    lanePaths = new Array(countryKeys.length);
    otherLanes = new Path2D();
    const { lanes } = map;
    for (let j = 0; j < lanes.length; j += 2) {
      const [a, b] = [lanes[j], lanes[j + 1]];
      const c = ownerIdx[a];
      let path = otherLanes;
      if (c >= 0 && c === ownerIdx[b]) path = lanePaths[c] || (lanePaths[c] = new Path2D());
      path.moveTo(sx[a], sy[a]);
      path.lineTo(sx[b], sy[b]);
    }

    capitals = new Set();
    for (let j = 0; j < map.capitals.length; j += 2) {
      const i = map.capitals[j];
      if (ownerIdx[i] >= 0 && countryKeys[ownerIdx[i]] === map.capitals[j + 1]) capitals.add(i);
    }
    placedNames.key = null;
    return true;
  }

  // A name with its box on the map. Its picture is painted when it is first seen.
  function placeName(letters) {
    const size = letters[0].size;
    const [xs, ys] = [letters.map(({ x }) => x), letters.map(({ y }) => y)];
    const box = [Math.min(...xs) - size, Math.min(...ys) - size, Math.max(...xs) + size, Math.max(...ys) + size];
    return { letters: letters.filter(({ ch }) => ch !== " "), size, box, picture: null };
  }
  function freeNames(shape) {
    for (const name of shape.names) {
      art.freeCanvas(name.picture);
      name.picture = null;
    }
  }

  // Colonies are only shown in the space of a country, as the others may be hidden.
  const colonyCount = (i) => (ownerIdx[i] < 0 ? 0 : map.colonies[i].filter((date) => date <= currentDays).length);

  const starbaseLevel = (i) => (ownerIdx[i] < 0 ? null : ownerAt(map.starbases[i], currentDays));
  // The types of the megastructures of a system
  function structures(i) {
    const list = map.structures[i];
    const isThere = (type, k) => k % 3 === 0 && list[k + 1] <= currentDays && (list[k + 2] === null || list[k + 2] > currentDays);
    return list.filter(isThere);
  }
  const STARBASE_ICONS = { starport: "level1", starhold: "level2", starfortress: "level3", citadel: "level4" };
  function systemIcons(i) {
    const level = starbaseLevel(i);
    return [colonyCount(i) && "colony", level && STARBASE_ICONS[level], structures(i).length && "structure"].filter(Boolean);
  }

  // ---------------------------------------------------------------- view
  function fitView() {
    let [minX, maxX, minY, maxY] = [Infinity, -Infinity, Infinity, -Infinity];
    for (let i = 0; i < n; i++) {
      minX = Math.min(minX, sx[i]);
      maxX = Math.max(maxX, sx[i]);
      minY = Math.min(minY, sy[i]);
      maxY = Math.max(maxY, sy[i]);
    }
    if (!Number.isFinite(maxX - minX + maxY - minY)) [minX, maxX, minY, maxY] = [0, 0, 0, 0];
    // room for the territory of the outer systems, and a small margin
    const w = maxX - minX + 2.5 * R;
    const h = maxY - minY + 2.5 * R;
    baseScale = Math.min((vw || 800) / w, (vh || 800) / h) * Math.pow(2, -0.12);
    view = { cx: (minX + maxX) / 2, cy: (minY + maxY) / 2, scale: baseScale };
  }

  // The first view is the one in the address (#x,y,dz), if there is one, so that it survives a reload.
  function firstView() {
    fitView();
    fitted = true;
    const [cx, cy, zoom] = location.hash.slice(1).split(",").map(Number);
    if (Number.isFinite(cx + cy + zoom)) view = { cx, cy, scale: clampScale(baseScale * Math.pow(2, zoom)) };
  }
  let hashTimer = 0;
  function viewChanged() {
    clearTimeout(hashTimer);
    hashTimer = setTimeout(() => {
      history.replaceState(history.state, "", `#${view.cx.toFixed(1)},${view.cy.toFixed(1)},${dz().toFixed(2)}`);
    }, 400);
  }

  const dz = () => Math.log2(view.scale / baseScale);

  function clampScale(s) {
    return clamp(s, baseScale * Math.pow(2, MIN_DZOOM), baseScale * Math.pow(2, MAX_DZOOM));
  }

  const toScreenX = (x) => (x - view.cx) * view.scale + vw / 2;
  const toScreenY = (y) => vh / 2 - (y - view.cy) * view.scale;
  const toMapX = (px) => view.cx + (px - vw / 2) / view.scale;
  const toMapY = (py) => view.cy - (py - vh / 2) / view.scale;

  function zoomAt(px, py, factor) {
    const next = clampScale(view.scale * factor);
    const wx = toMapX(px);
    const wy = toMapY(py);
    view.scale = next;
    view.cx = wx - (px - vw / 2) / next;
    view.cy = wy + (py - vh / 2) / next;
    viewChanged();
  }

  function panBy(dx, dy) {
    view.cx -= dx / view.scale;
    view.cy += dy / view.scale;
    drift.x += dx;
    drift.y += dy;
    viewChanged();
  }

  // Moves the view for a zoom button.
  function animateView(target) {
    stopInertia();
    const start = { ...view };
    const startTime = performance.now();
    moveView((now) => {
      const t = smoothstep(0, 250, now - startTime);
      view.scale = start.scale * Math.pow(target.scale / start.scale, t);
      // the centre moves so that no point of the map goes back and forth
      const part = target.scale === start.scale ? t : (1 / view.scale - 1 / start.scale) / (1 / target.scale - 1 / start.scale);
      view.cx = start.cx + (target.cx - start.cx) * part;
      view.cy = start.cy + (target.cy - start.cy) * part;
      viewChanged();
      return t < 1;
    });
  }

  // ---------------------------------------------------------------- drawing
  // Like requestAnimationFrame, but not more often than MIN_FRAME_TIME.
  let lastFrameAt = 0;
  function requestFrame(callback) {
    requestAnimationFrame((now) => {
      if (now - lastFrameAt < MIN_FRAME_TIME) return requestFrame(callback);
      lastFrameAt = now;
      callback(now);
    });
  }

  let drawQueued = false;
  function requestDraw() {
    if (drawQueued) return;
    drawQueued = true;
    requestFrame((now) => {
      drawQueued = false;
      draw();
      watchFrame(now);
    });
  }

  // The effects are switched off where they make the map slow, for example without a GPU, unless the user has
  // chosen. What counts is how soon the browser is ready for another frame, not how often there is input.
  const SLOW_FRAME = 40; // ms
  const isSlow = slowFrames(SLOW_FRAME, 30);
  let canSwitchOff = storedEffects === null;
  function watchFrame(now) {
    if (!canSwitchOff || recording || !document.hasFocus()) return;
    requestAnimationFrame((next) => {
      if (!canSwitchOff || !document.hasFocus() || !isSlow(next - now)) return;
      canSwitchOff = false;
      try {
        sessionStorage.setItem(EFFECTS_KEY, "0");
      } catch (e) {}
      root.querySelector('[data-galaxy-option="effects"]').checked = false;
      setEffects(false);
      requestDraw();
    });
  }

  // While another window has the focus, that is the game most of the time, which needs the memory.
  // Keep country name canvases (~0.7 MB total) so unfocused live imports do not re-rasterize them.
  window.addEventListener("blur", () => {
    freeTerritoryPicture();
  });

  function useScreenSpace() {
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  function useMapSpace() {
    const s = dpr * view.scale;
    ctx.setTransform(s, 0, 0, -s, (dpr * vw) / 2 - view.cx * s, (dpr * vh) / 2 + view.cy * s);
  }
  // from (-1, -1) in one corner of the canvas to (1, 1) in the other
  function useUnitSpace(target) {
    const { width, height } = target.canvas;
    target.setTransform(width / 2, 0, 0, height / 2, width / 2, height / 2);
  }

  const isVisible = (x, y, margin) => x > -margin && y > -margin && x < vw + margin && y < vh + margin;
  const isBoxVisible = ([x0, y0, x1, y1], margin = 0) =>
    toScreenX(x1) > -margin && toScreenX(x0) < vw + margin && toScreenY(y0) > -margin && toScreenY(y1) < vh + margin;

  // Draws a sprite around a point on the screen, `size` pixels wide.
  function drawSprite(name, color, x, y, size, opacity) {
    ctx.globalAlpha = opacity;
    ctx.drawImage(art.sprite(name, color, size * dpr), x - size / 2, y - size / 2, size, size);
  }

  // A length on the map in pixels, within limits
  const px = (length, min, max) => clamp(length * view.scale, min, max);

  function draw() {
    if (!map || !vw || !vh) return;
    if (pixelRatio() !== dpr) resize(); // the window is on another monitor now
    const d = dz();
    drawBackground(d);
    drawTerritory();
    if (options.lanes) drawLanes(d);
    // over the stars where they are dots, and behind them where they can be told apart
    const areNamesBehind = d > SYSTEM_NAMES_DZOOM;
    if (areNamesBehind) drawCountryNames(d);
    drawStars(d);
    drawMarkers();
    if (options.effects) drawVignette();
    if (!areNamesBehind) drawCountryNames(d);
    if (options.nebulae) drawNebulaNames();
    drawSystemNames(d);
    ctx.globalAlpha = 1;
  }

  function unitGradient(x, y, radius, stops) {
    const gradient = ctx.createRadialGradient(x, y, 0, x, y, radius);
    for (const [at, color] of stops) gradient.addColorStop(at, color);
    return gradient;
  }
  const SKY = [
    unitGradient(0, -0.1, 0.95, [[0, "rgba(30,32,58,0.4)"], [1, "rgba(30,32,58,0)"]]),
    unitGradient(0.6, 0.8, 1.4, [[0, "rgba(18,38,60,0.25)"], [1, "rgba(18,38,60,0)"]]),
  ];
  // The empty sky, painted once per size. In a much smaller picture, the steps of the gradients would show.
  const sky = art.newCanvas(1, 1);
  function paintSky() {
    sky.width = Math.ceil(canvas.width / 2);
    sky.height = Math.ceil(canvas.height / 2);
    const paint = sky.getContext("2d", { alpha: false });
    useUnitSpace(paint);
    for (const fill of ["#03050b", ...SKY]) {
      paint.fillStyle = fill;
      paint.fillRect(-1, -1, 2, 2);
    }
  }
  const VIGNETTE = unitGradient(0, 0, Math.SQRT2, [[0, "rgba(0,0,0,0)"], [0.55, "rgba(0,0,0,0)"], [1, "rgba(0,0,0,0.35)"]]);

  function drawBackground(d) {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 1;
    if (!options.effects) {
      ctx.fillStyle = "#03050b";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      return;
    }
    ctx.drawImage(sky, 0, 0, canvas.width, canvas.height);
    for (const { tile, pattern, speed } of backgroundStars) {
      const x = Math.round((drift.x * speed * dpr) % tile.width);
      const y = Math.round((drift.y * speed * dpr) % tile.height);
      ctx.setTransform(1, 0, 0, 1, x, y);
      ctx.fillStyle = pattern;
      ctx.fillRect(-x, -y, canvas.width, canvas.height);
    }

    ctx.globalCompositeOperation = "lighter";
    useScreenSpace();
    const drawTexture = (image, x0, y0, x1, y1) => {
      const [left, top, right, bottom] = [toScreenX(x0), toScreenY(y1), toScreenX(x1), toScreenY(y0)];
      if (right < 0 || bottom < 0 || left > vw || top > vh) return;
      ctx.drawImage(image, left, top, right - left, bottom - top);
    };
    if (haze) {
      ctx.globalAlpha = 0.3 - 0.15 * smoothstep(1, 4, d);
      drawTexture(haze.image, haze.x0, haze.y0, haze.x1, haze.y1);
    }
    // one picture from afar, where all of the dust is in view
    const single = dustPicture ? smoothstep(0.5, 1.1, d) : 1;
    if (single < 1) {
      ctx.globalAlpha = 1 - single;
      drawTexture(dustPicture, haze.x0, haze.y0, haze.x1, haze.y1);
    }
    ctx.globalAlpha = single;
    for (const { color, size, points } of single > 0 ? dust : []) {
      ctx.fillStyle = color;
      for (let k = 0; k < points.length; k += 2) {
        const x = toScreenX(points[k]);
        const y = toScreenY(points[k + 1]);
        if (isVisible(x, y, 2)) ctx.fillRect(x - size / 2, y - size / 2, size, size);
      }
    }
    if (options.nebulae) {
      ctx.globalAlpha = 0.3 + 0.15 * smoothstep(0.5, 2, d);
      for (const { image, x, y, radius } of nebulae) {
        const r = 1.9 * radius;
        if (image) drawTexture(image, x - r, y - r, x + r, y + r);
      }
    }
    ctx.globalCompositeOperation = "source-over";
  }

  function drawVignette() {
    useUnitSpace(ctx);
    ctx.globalAlpha = 1;
    ctx.fillStyle = VIGNETTE;
    ctx.fillRect(-1, -1, 2, 2);
  }

  // The glow inside a border is made of lines of these widths (in units of R), on top of each other.
  const GLOW_WIDTHS = [0.48, 0.34, 0.21, 0.1];
  const GLOW_OPACITY = 0.05;

  // Paints the territories in view, and `margin` pixels around it.
  function paintTerritory(target, margin) {
    const s = view.scale;
    const [left, top] = [margin + vw / 2 - view.cx * s, margin + vh / 2 + view.cy * s];
    target.setTransform(dpr * s, 0, 0, -dpr * s, dpr * left, dpr * top);
    target.globalAlpha = 1;
    shapes.forEach((shape, c) => {
      if (!shape || !isBoxVisible(shape.box, margin)) return;
      const { path, box } = shape;
      const { fill, glow, border } = countryInfo[c];
      // half of a line is inside the border, and only that half is drawn
      target.save();
      target.clip(path);
      target.fillStyle = fill;
      target.fillRect(box[0], box[1], box[2] - box[0], box[3] - box[1]);
      const line = (width, color) => {
        target.lineWidth = width;
        target.strokeStyle = color;
        target.stroke(path);
      };
      target.lineJoin = "bevel";
      if (options.effects) {
        for (const width of GLOW_WIDTHS) line(2 * width * Math.min(R, 70 / s), glow);
      }
      line(2.6 / s, "rgba(4,6,14,0.47)"); // keeps neighbours apart
      line(2.4 / s, border);
      target.restore();
    });
  }

  // The territories cost more than all the rest. While the map is dragged or zoomed, they come from a picture
  // that reaches beyond the edges of the screen, scaled during a zoom and repainted sharply once it settles.
  const MARGIN = 180; // px
  const territoryPicture = {
    canvas: art.newCanvas(0, 0),
    ver: null,
    cx: 0,
    cy: 0,
    scale: 0,
    timer: 0,
    settle: 0,
    settled: false,
  };
  let lastTerritory = {}; // what the last frame showed: {ver, cx, cy, scale}
  function freeTerritoryPicture() {
    clearTimeout(territoryPicture.settle);
    art.freeCanvas(territoryPicture.canvas);
    territoryPicture.ver = null;
  }
  function drawTerritory() {
    const { cx, cy, scale } = view;
    const ver = [dpr, vw, vh, shapesVersion].join();
    const isMoving =
      lastTerritory.ver === ver &&
      (lastTerritory.cx !== cx || lastTerritory.cy !== cy || lastTerritory.scale !== scale);
    lastTerritory = { ver, cx, cy, scale };
    const picture = territoryPicture;
    if (recording || (picture.ver !== ver && !isMoving)) return paintTerritory(ctx, 0);

    const q = picture.scale ? scale / picture.scale : 0;
    const covers =
      picture.ver === ver &&
      Math.abs(cx - picture.cx) * picture.scale + (vw / 2) * (picture.scale / scale) <= vw / 2 + MARGIN &&
      Math.abs(cy - picture.cy) * picture.scale + (vh / 2) * (picture.scale / scale) <= vh / 2 + MARGIN;
    if (picture.ver !== ver || !covers || q < 0.65 || q > 1.6 || (picture.settled && q !== 1)) {
      picture.canvas.width = canvas.width + 2 * MARGIN * dpr; // clears it
      picture.canvas.height = canvas.height + 2 * MARGIN * dpr;
      paintTerritory(picture.canvas.getContext("2d"), MARGIN);
      Object.assign(picture, { ver, cx, cy, scale });
    }
    picture.settled = false;
    const ratio = scale / picture.scale;
    const s = dpr * scale;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 1;
    if (ratio === 1) {
      ctx.drawImage(
        picture.canvas,
        Math.round((picture.cx - cx) * s - MARGIN * dpr),
        Math.round((cy - picture.cy) * s - MARGIN * dpr)
      );
    } else {
      const w = picture.canvas.width * ratio;
      const h = picture.canvas.height * ratio;
      ctx.drawImage(
        picture.canvas,
        canvas.width / 2 + (picture.cx - cx) * s - w / 2,
        canvas.height / 2 + (cy - picture.cy) * s - h / 2,
        w,
        h
      );
    }
    clearTimeout(picture.settle);
    if (ratio !== 1) {
      picture.settle = setTimeout(() => {
        picture.settled = true;
        requestDraw();
      }, 150);
    }
    clearTimeout(picture.timer);
    picture.timer = setTimeout(freeTerritoryPicture, 2000);
  }

  function drawLanes(d) {
    useMapSpace();
    // source-over: stroking Path2D with "lighter" demotes Firefox's GPU Canvas2D to software rendering
    ctx.globalAlpha = 0.35 + 0.5 * smoothstep(0.3, 1.8, d);
    ctx.lineWidth = px(0.05 * R, 0.7, 1.8) / view.scale;
    ctx.strokeStyle = LANE_COLOR;
    ctx.stroke(otherLanes);
    lanePaths.forEach((path, c) => {
      ctx.strokeStyle = countryInfo[c].lane;
      ctx.stroke(path);
    });
  }

  // How much of the special stars can be seen, which are dots like all others from afar
  const starDetail = (d) => smoothstep(0.8, 2.4, d);

  // A star with its glow as one picture per quarter-octave of zoom, scaled smoothly between steps.
  function starPicture(look, d) {
    const qd = Math.round(d * 4) / 4;
    const key = [qd, baseScale, dpr, R].join();
    if (look.paintedFor === key) return look.picture;
    const qScale = baseScale * Math.pow(2, qd);
    const qpx = (length, min, max) => clamp(length * qScale, min, max);
    const { star, scale, picture } = look;
    const detail = starDetail(qd);
    const parts = [
      ["glow", star.color, qpx(0.7 * R * scale, 5, 150), 0.59 * (0.25 + 0.55 * detail)],
      ["glow", star.bright, qpx(0.3 * R * scale, 2, 48), 0.35 + 0.65 * detail],
    ];
    if (star.flare && qd > 1.4) parts.push(["flare", star.bright, qpx(0.6 * R * scale, 0, 110), 0.35 * smoothstep(1.4, 2.8, qd)]);
    if (star.ring && detail > 0) parts.push(["ring", star.color, qpx(0.36 * R, 0, 60), 0.35 * detail]);
    if (star.beam && detail > 0) parts.push(["beam", star.bright, qpx(0.8 * R, 0, 150), 0.47 * detail]);
    const size = Math.ceil(dpr * Math.max(...parts.map((part) => part[2]))) + 2;
    picture.width = picture.height = size; // clears it
    const paint = picture.getContext("2d");
    paint.globalCompositeOperation = "lighter";
    for (const [name, color, width, opacity] of parts) {
      paint.globalAlpha = opacity;
      paint.drawImage(art.sprite(name, color, width * dpr), (size - width * dpr) / 2, (size - width * dpr) / 2, width * dpr, width * dpr);
    }
    paint.globalAlpha = 0.5 + 0.5 * detail;
    paint.fillStyle = rgb(star.bright);
    paint.beginPath();
    paint.arc(size / 2, size / 2, dpr * qpx(0.045 * R * scale, qpx(0.05 * R, 0.5, 1), 4), 0, 2 * Math.PI);
    paint.fill();
    look.paintedFor = key;
    look.paintedScale = qScale;
    return picture;
  }

  function drawStars(d) {
    useScreenSpace();
    const detail = starDetail(d);
    const blackHoles = [];
    const signs = []; // of the bypasses
    for (let i = 0; i < n; i++) {
      const cx = toScreenX(sx[i]);
      const cy = toScreenY(sy[i]);
      if (!isVisible(cx, cy, 80)) continue;
      const { stars, bypass } = systemInfo[i];
      for (const { dx, dy, look } of stars) {
        (look ? look.places : blackHoles).push(cx + dx * R * view.scale, cy - dy * R * view.scale);
      }
      if (bypass && detail > 0) signs.push([bypass, cx, cy]);
    }
    if (!options.effects) {
      ctx.globalAlpha = 0.85;
      for (const look of starLooks.values()) {
        const { places, star, scale } = look;
        if (!places.length) continue;
        const r = px(0.055 * R * scale, 1.1, 4.5);
        ctx.fillStyle = rgb(star.bright);
        ctx.beginPath();
        for (let k = 0; k < places.length; k += 2) {
          ctx.moveTo(places[k] + r, places[k + 1]);
          ctx.arc(places[k], places[k + 1], r, 0, 2 * Math.PI);
        }
        ctx.fill();
        places.length = 0;
      }
      for (const [bypass, x, y] of signs) {
        const sign = bypass.kind === "wormhole" ? "ring" : "gate";
        const opacity = (bypass.isActive ? 0.9 : 0.45) * 0.7 * detail;
        drawSprite(sign, GATE_COLORS[bypass.kind] || GATE_COLORS.gateway, x, y, px(0.42 * R, 0, 26), opacity);
      }
    } else {
      ctx.globalCompositeOperation = "lighter";
      ctx.globalAlpha = 1;
      for (const look of starLooks.values()) {
        const { places } = look;
        if (!places.length) continue;
        const picture = starPicture(look, d);
        const size = (picture.width / dpr) * (view.scale / look.paintedScale);
        for (let k = 0; k < places.length; k += 2) {
          ctx.drawImage(picture, places[k] - size / 2, places[k + 1] - size / 2, size, size);
        }
        places.length = 0;
      }
      for (const [bypass, x, y] of signs) {
        const sign = bypass.kind === "wormhole" ? "ring" : "gate";
        const opacity = (bypass.isActive ? 0.9 : 0.45) * 0.7 * detail;
        drawSprite(sign, GATE_COLORS[bypass.kind] || GATE_COLORS.gateway, x, y, px(0.42 * R, 0, 26), opacity);
      }
      ctx.globalCompositeOperation = "source-over";
    }
    for (let k = 0; k < blackHoles.length; k += 2) {
      if (detail < 1) {
        ctx.globalAlpha = 0.6 * (1 - detail);
        ctx.fillStyle = "rgb(190,165,150)";
        ctx.fillRect(blackHoles[k] - 1, blackHoles[k + 1] - 1, 2, 2);
      }
      if (detail > 0) drawSprite("blackHole", "", blackHoles[k], blackHoles[k + 1], px(0.6 * R, 5, 130), detail);
    }
  }

  function drawMarkers() {
    useScreenSpace();
    for (const i of capitals) {
      const x = toScreenX(sx[i]);
      const y = toScreenY(sy[i]);
      if (isVisible(x, y, 20)) drawSprite("capital", countryInfo[ownerIdx[i]].brightRgb, x, y, px(0.32 * R, 5, 16), 0.92);
    }
    if (selectedIndex < 0) return;
    const [x, y] = [toScreenX(sx[selectedIndex]), toScreenY(sy[selectedIndex])];
    drawSprite("halo", [255, 214, 130], x, y, 30, 0.6);
    // where the wormhole leads to; all of them at once would criss-cross the map
    const { bypass } = systemInfo[selectedIndex];
    if (!bypass || bypass.kind !== "wormhole") return;
    const other = systemInfo.findIndex((s, i) => i !== selectedIndex && s.bypass && s.bypass.network === bypass.network);
    if (other < 0) return;
    const [x2, y2] = [toScreenX(sx[other]), toScreenY(sy[other])];
    ctx.globalAlpha = 0.6;
    ctx.strokeStyle = "rgb(190,150,235)";
    ctx.lineWidth = 1.4;
    ctx.setLineDash([7, 5]);
    ctx.beginPath();
    ctx.moveTo(x, y);
    ctx.quadraticCurveTo((x + x2) / 2 - 0.18 * (y2 - y), (y + y2) / 2 + 0.18 * (x2 - x), x2, y2);
    ctx.stroke();
    ctx.setLineDash([]);
  }

  // ---------------------------------------------------------------- names
  // The names of countries show once they can be read, and give way to the names of the systems.
  function drawCountryNames(d) {
    const dim = 1 - 0.55 * smoothstep(0.5, 1.2, d);
    useScreenSpace();
    shapes.forEach((shape, c) => {
      if (!shape) return;
      for (const name of shape.names) {
        const height = name.size * view.scale;
        const opacity = smoothstep(7, 12, height) * (1 - smoothstep(32, 64, height)) * dim;
        if (opacity < 0.02 || !isBoxVisible(name.box)) continue;
        const [x0, y0, x1, y1] = name.box;
        ctx.globalAlpha = opacity;
        ctx.drawImage(
          namePicture(name, countryInfo[c].label, height),
          toScreenX(x0),
          toScreenY(y1),
          (x1 - x0) * view.scale,
          (y1 - y0) * view.scale
        );
      }
    });
  }

  // The picture of a name, as drawing outlined letters is slow. Its resolution is right for a range of zooms.
  function namePicture(name, color, height) {
    const fontSize = Math.round(Math.min(48 * dpr, Math.max(16 * dpr, Math.pow(2, Math.ceil(Math.log2(height * dpr))))));
    if (name.picture && name.fontSize === fontSize && name.color === color) return name.picture;
    art.freeCanvas(name.picture);
    const [x0, y0, x1, y1] = name.box;
    const scale = fontSize / name.size;
    const picture = art.newCanvas(Math.ceil((x1 - x0) * scale), Math.ceil((y1 - y0) * scale));
    const paint = picture.getContext("2d");
    paint.textAlign = "center";
    paint.textBaseline = "middle";
    paint.lineJoin = "round";
    paint.font = `400 ${fontSize}px ${COUNTRY_FONT}`;
    paint.lineWidth = Math.min(3 * dpr, 0.16 * fontSize);
    paint.strokeStyle = OUTLINE;
    paint.fillStyle = color;
    for (const [write, opacity] of [["strokeText", 0.45], ["fillText", 0.8]]) {
      paint.globalAlpha = opacity;
      for (const { ch, x, y, angle } of name.letters) {
        const [cos, sin] = [Math.cos(angle), Math.sin(angle)];
        paint.setTransform(cos, -sin, sin, cos, (x - x0) * scale, (y1 - y) * scale);
        paint[write](ch, 0, 0);
      }
    }
    Object.assign(name, { picture, fontSize, color });
    return picture;
  }

  function drawNebulaNames() {
    useScreenSpace();
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.strokeStyle = OUTLINE;
    for (const { spacedName, x, y, radius, color } of nebulae) {
      const height = 0.2 * radius * view.scale;
      const opacity = smoothstep(8, 13, height) * (1 - smoothstep(26, 45, height));
      if (opacity < 0.02) continue;
      const left = toScreenX(x);
      const top = toScreenY(y + 0.55 * radius);
      if (!isVisible(left, top, 250)) continue;
      ctx.font = `400 ${height}px ${COUNTRY_FONT}`;
      ctx.lineWidth = 2;
      ctx.globalAlpha = 0.6 * opacity;
      ctx.strokeText(spacedName, left, top);
      ctx.fillStyle = color;
      ctx.globalAlpha = 0.47 * opacity;
      ctx.fillText(spacedName, left, top);
    }
  }

  // Systems with more to them get their names first.
  function importance(i) {
    const { bypass, isSpecial } = systemInfo[i];
    return (
      (capitals.has(i) ? 1000 : 0) + 40 * colonyCount(i) + 8 * icons[i].length + (bypass ? 25 : 0) + (isSpecial ? 20 : 0) + (ownerIdx[i] >= 0 ? 10 : 0)
    );
  }

  // The names that fit without overlapping, for zoom steps of a quarter: so they do not flicker.
  const placedNames = { key: null, list: [] };
  function placeSystemNames(d) {
    const key = Math.round(4 * d);
    if (placedNames.key === key) return placedNames.list;
    const scale = baseScale * Math.pow(2, key / 4);
    const least = d < 1.9 ? 30 : d < 2.7 ? 10 : 0; // only the important ones from afar
    const ranked = Array.from({ length: n }, (_, i) => ({ i, score: importance(i) }))
      .filter(({ score }) => score >= least)
      .sort((a, b) => b.score - a.score);
    const CELL = 64;
    const grid = new Map();
    const list = [];
    for (const { i } of ranked) {
      const size = capitals.has(i) ? 12.5 : 11;
      const x0 = sx[i] * scale + nameOffset(i, scale);
      const x1 = x0 + systemNameWidth(map.names[i]) * size + 8 + ICON_SIZE * icons[i].length;
      const y0 = -sy[i] * scale - size / 2 - 7;
      const y1 = y0 + size + 14;
      const cells = [];
      for (let gx = Math.floor(x0 / CELL); gx <= Math.floor(x1 / CELL); gx++) {
        for (let gy = Math.floor(y0 / CELL); gy <= Math.floor(y1 / CELL); gy++) cells.push(`${gx},${gy}`);
      }
      const overlaps = cells.some((cell) =>
        (grid.get(cell) || []).some((b) => b[0] < x1 && x0 < b[2] && b[1] < y1 && y0 < b[3])
      );
      if (overlaps) continue;
      for (const cell of cells) {
        if (!grid.has(cell)) grid.set(cell, []);
        grid.get(cell).push([x0, y0, x1, y1]);
      }
      list.push({ i, size });
    }
    Object.assign(placedNames, { key, list });
    return list;
  }

  // The gap between a system and its name, which leaves room for what is drawn there.
  function nameOffset(i, scale) {
    const { stars, bypass } = systemInfo[i];
    let reach = stars.length > 1 ? 0.16 : 0.05;
    if (STARS[stars[0].type].ring) reach = 0.17;
    if (stars[0].type === "black_hole") reach = 0.28;
    if (bypass) reach = Math.max(reach, 0.2);
    return 6 + Math.min(R * scale * reach, 120) + (capitals.has(i) ? 3 : 0);
  }

  function drawSystemNames(d) {
    if (!options.names || d <= SYSTEM_NAMES_DZOOM) return;
    useScreenSpace();
    const fade = smoothstep(SYSTEM_NAMES_DZOOM, SYSTEM_NAMES_DZOOM + 0.4, d);
    ctx.textAlign = "left";
    ctx.textBaseline = "middle";
    ctx.lineJoin = "round";
    ctx.strokeStyle = OUTLINE;
    ctx.lineWidth = 3;
    let fontSize = 0;
    const withIcons = [];
    for (const { i, size } of placeSystemNames(d)) {
      const x = toScreenX(sx[i]) + nameOffset(i, view.scale);
      const y = toScreenY(sy[i]);
      if (!isVisible(x, y, 200)) continue;
      if (size !== fontSize) {
        ctx.font = `500 ${size}px ${SYSTEM_FONT}`;
        fontSize = size;
      }
      ctx.globalAlpha = 0.6 * fade;
      ctx.strokeText(map.names[i], x, y);
      ctx.globalAlpha = fade;
      ctx.fillStyle =
        ownerIdx[i] < 0 ? "rgba(150,168,190,0.55)" : capitals.has(i) ? "rgba(205,214,228,0.92)" : "rgba(205,214,228,0.73)";
      ctx.fillText(map.names[i], x, y);
      if (icons[i].length) withIcons.push([i, x + systemNameWidth(map.names[i]) * size + 4, y - ICON_SIZE / 2]);
    }
    // all at once, as switching between texts and pictures is slow
    ctx.globalAlpha = 0.8 * fade;
    for (const [i, x, y] of withIcons) {
      icons[i].forEach((name, k) => {
        const icon = art.sprite(name, ICON_COLORS[name] || [168, 192, 224], 2 * ICON_SIZE);
        ctx.drawImage(icon, x + k * (ICON_SIZE + 1), y, ICON_SIZE, ICON_SIZE);
      });
    }
  }

  // ---------------------------------------------------------------- sizing
  const pixelRatio = () => Math.min(window.devicePixelRatio || 1, 2); // more would cost a lot and hardly show

  function resize() {
    const rect = stage.getBoundingClientRect();
    const w = Math.round(rect.width);
    const h = Math.round(rect.height);
    const ratio = pixelRatio();
    if (w === vw && h === vh && ratio === dpr) return;
    const first = !vw || !vh;
    vw = w;
    vh = h;
    if (options.effects && (ratio !== dpr || !backgroundStars.length)) {
      backgroundStars = art.backgroundStars(art.hashText(cfg.gameName), ratio).map((layer) => ({
        ...layer,
        pattern: ctx.createPattern(layer.tile, "repeat"),
      }));
    }
    const hasOtherRatio = ratio !== dpr;
    dpr = ratio;
    if (options.effects && hasOtherRatio && haze) paintDust();
    canvas.width = Math.max(1, Math.round(vw * dpr));
    canvas.height = Math.max(1, Math.round(vh * dpr));
    canvas.style.width = vw + "px";
    canvas.style.height = vh + "px";
    if (options.effects) paintSky();
    if (map && vw && vh) {
      if (!fitted || first) {
        firstView();
      }
      requestDraw();
    }
  }

  // ---------------------------------------------------------------- picking
  function nearestSystem(left, top) {
    let best = -1;
    const reach = Math.max(PICK_RADIUS, px(0.12 * R, 0, 40));
    let bestD = reach * reach;
    for (let i = 0; i < n; i++) {
      const dx = toScreenX(sx[i]) - left;
      if (dx > reach || dx < -reach) continue;
      const dy = toScreenY(sy[i]) - top;
      const d2 = dx * dx + dy * dy;
      if (d2 <= bestD) {
        bestD = d2;
        best = i;
      }
    }
    return best;
  }

  // What there is to say about a system, one text per line.
  function systemFacts(i) {
    const { bypass } = systemInfo[i];
    const colonies = colonyCount(i);
    const facts = [map.classNames[map.stars[i]] || ""];
    if (bypass) facts.push(map.classNames[bypass.kind]);
    if (capitals.has(i)) facts.push(format(labels.capital, { country: countryInfo[ownerIdx[i]].name }));
    if (colonies) facts.push(format(labels.colonies, { num: colonies }));
    if (starbaseLevel(i)) facts.push(map.classNames[starbaseLevel(i)]);
    for (const type of new Set(structures(i))) facts.push(map.classNames[type]);
    return facts.filter(Boolean);
  }

  let tooltipAt = null; // {left, top} while it is shown
  let tooltipText = null;
  let tooltipW = 0;
  let tooltipH = 0;
  let lastCursor = "";
  // Shows what is at a point: a system, or else the country.
  function showTooltip(left, top) {
    const i = nearestSystem(left, top);
    let lines = null;
    if (i >= 0) {
      const owner = ownerIdx[i] >= 0 ? countryInfo[ownerIdx[i]].name : labels.unclaimed;
      lines = [map.names[i], ...systemFacts(i), owner];
    } else {
      const system = territory.systemAt(toMapX(left), toMapY(top));
      const c = system >= 0 ? ownerIdx[system] : -1;
      if (c >= 0) lines = [countryInfo[c].name, format(labels.systems, { num: shapes[c].systems.length })];
    }
    const cursor = i >= 0 ? "pointer" : "grab";
    if (cursor !== lastCursor) {
      canvas.style.cursor = cursor;
      lastCursor = cursor;
    }
    if (!lines) return hideTooltip();
    const text = lines.join("\n");
    tooltipAt = { left, top };
    if (text !== tooltipText) {
      tooltipText = text;
      tooltip.textContent = text;
      tooltip.style.display = "block";
      tooltipW = tooltip.offsetWidth;
      tooltipH = tooltip.offsetHeight;
    }
    const tx = Math.max(0, Math.min(left + 12, vw - tooltipW - 4));
    const ty = Math.max(0, Math.min(top + 12, vh - tooltipH - 4));
    tooltip.style.transform = `translate3d(${tx}px, ${ty}px, 0)`;
  }
  function hideTooltip() {
    if (!tooltipAt && tooltipText === null) return;
    tooltipAt = null;
    tooltipText = null;
    tooltip.style.display = "none";
  }

  const panel = window.galaxySystem.createPanel(panelEl, {
    historyUrl: cfg.historyUrl,
    systemUrl: cfg.systemUrl,
    labels,
    format,
    escapeHtml,
    daysToDate,
    animate: () => options.effects,
    onClose() {
      selectedSystem = null;
      selectedIndex = -1;
      requestDraw();
    },
  });

  // Shows a system in the panel, also after its owner or the date changed.
  function showSelection(i) {
    if (i < 0) return;
    selectedSystem = map.sysids[i];
    selectedIndex = i;
    const owner = ownerIdx[i] >= 0 ? countryInfo[ownerIdx[i]] : null;
    const facts = [map.classNames[map.stars[i]]];
    const { bypass } = systemInfo[i];
    if (bypass) facts.push(map.classNames[bypass.kind]);
    if (capitals.has(i)) facts.push(format(labels.capital, { country: owner.name }));
    panel.show(
      {
        id: map.sysids[i],
        name: map.names[i],
        ownerName: owner && owner.name,
        ownerId: owner && owner.id,
        color: owner && owner.bright,
        facts: facts.filter(Boolean),
      },
      currentDays
    );
  }

  // Moves the map if the panel covers the selected system.
  function uncoverSelection() {
    const [x, y] = [toScreenX(sx[selectedIndex]), toScreenY(sy[selectedIndex])];
    const { offsetLeft, offsetTop, offsetWidth, offsetHeight } = panelEl;
    const margin = 40;
    const [right, bottom] = [offsetLeft + offsetWidth + margin, offsetTop + offsetHeight + margin];
    if (x > right || y > bottom || y < offsetTop - margin) return;
    const isBesides = right < 0.75 * vw; // otherwise it is at the bottom
    animateView({
      cx: view.cx - (isBesides ? (right + margin - x) / view.scale : 0),
      cy: view.cy - (isBesides ? 0 : (y - (offsetTop - margin)) / view.scale),
      scale: view.scale,
    });
  }

  // ---------------------------------------------------------------- input
  const pointers = new Map(); // pointerId -> {x, y}
  let dragMoved = 0;
  let pinchDist = 0;
  let velocity = { x: 0, y: 0, t: 0 };

  const localPos = (e) => {
    const rect = canvas.getBoundingClientRect();
    return { x: e.clientX - rect.left, y: e.clientY - rect.top };
  };

  // Calls `step` before each frame to move the view, until it returns false or something else moves the view.
  let currentStep = null;
  function moveView(step) {
    currentStep = step;
    const next = (now) => {
      if (currentStep !== step) return;
      const goesOn = step(now);
      draw();
      watchFrame(now);
      if (goesOn) requestFrame(next);
    };
    requestFrame(next);
  }
  function stopInertia() {
    currentStep = null;
  }

  function startInertia(vx, vy) {
    stopInertia();
    let last = performance.now();
    moveView((now) => {
      const dt = Math.min(now - last, 50);
      last = now;
      panBy(vx * dt, vy * dt);
      const decay = Math.pow(0.995, dt);
      vx *= decay;
      vy *= decay;
      return Math.hypot(vx, vy) > 0.02;
    });
  }

  canvas.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    canvas.setPointerCapture(e.pointerId);
    stopInertia();
    pointers.set(e.pointerId, localPos(e));
    if (pointers.size === 1) {
      dragMoved = 0;
      velocity = { x: 0, y: 0, t: performance.now() };
    } else if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      pinchDist = Math.hypot(a.x - b.x, a.y - b.y);
    }
    hideTooltip();
  });

  canvas.addEventListener("pointermove", (e) => {
    const pos = localPos(e);
    if (!pointers.has(e.pointerId)) {
      // plain hover
      if (map) showTooltip(pos.x, pos.y);
      return;
    }
    const prev = pointers.get(e.pointerId);
    pointers.set(e.pointerId, pos);
    if (pointers.size === 1) {
      const dx = pos.x - prev.x;
      const dy = pos.y - prev.y;
      dragMoved += Math.abs(dx) + Math.abs(dy);
      const now = performance.now();
      const dt = Math.max(now - velocity.t, 1);
      velocity = { x: dx / dt, y: dy / dt, t: now };
      panBy(dx, dy);
      requestDraw();
    } else if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      const dist = Math.hypot(a.x - b.x, a.y - b.y);
      if (pinchDist > 0) {
        zoomAt((a.x + b.x) / 2, (a.y + b.y) / 2, dist / pinchDist);
        requestDraw();
      }
      pinchDist = dist;
      dragMoved = 99;
    }
  });

  function endPointer(e) {
    const wasOnly = pointers.size === 1;
    pointers.delete(e.pointerId);
    if (pointers.size < 2) pinchDist = 0;
    if (!wasOnly) return;
    if (dragMoved < 4 && e.type === "pointerup") {
      const pos = localPos(e);
      const i = map ? nearestSystem(pos.x, pos.y) : -1;
      if (i < 0) return;
      showSelection(i);
      requestDraw();
      uncoverSelection();
    } else if (e.type === "pointerup") {
      const age = performance.now() - velocity.t;
      if (age < 60 && Math.hypot(velocity.x, velocity.y) > 0.1) startInertia(velocity.x, velocity.y);
    }
  }
  canvas.addEventListener("pointerup", endPointer);
  canvas.addEventListener("pointercancel", endPointer);
  canvas.addEventListener("pointerleave", () => {
    if (pointers.size === 0) hideTooltip();
  });

  canvas.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      stopInertia();
      const pos = localPos(e);
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1;
      zoomAt(pos.x, pos.y, Math.pow(2, (-e.deltaY * unit) / 300));
      hideTooltip();
      requestDraw();
    },
    { passive: false }
  );

  // ---------------------------------------------------------------- buttons and options
  const zoomBy = (factor) => animateView({ ...view, scale: clampScale(view.scale * factor) });
  document.getElementById("galaxy-zoom-in").addEventListener("click", () => zoomBy(1.7));
  document.getElementById("galaxy-zoom-out").addEventListener("click", () => zoomBy(1 / 1.7));
  document.getElementById("galaxy-zoom-fit").addEventListener("click", () => {
    const from = view;
    fitView();
    const target = view;
    view = from;
    animateView(target);
  });
  function freeEffects() {
    art.freeCanvas(sky);
    for (const { tile } of backgroundStars) art.freeCanvas(tile);
    backgroundStars = [];
    if (haze) art.freeCanvas(haze.image);
    haze = null;
    art.freeCanvas(dustPicture);
    dustPicture = null;
    dust = [];
    for (const nebula of nebulae) {
      art.freeCanvas(nebula.image);
      nebula.image = null;
    }
    for (const look of starLooks.values()) {
      art.freeCanvas(look.picture);
      look.paintedFor = null;
    }
    texturesReady = false;
  }

  function setEffects(isOn) {
    options.effects = isOn;
    freeTerritoryPicture();
    if (isOn) {
      if (!backgroundStars.length) {
        backgroundStars = art.backgroundStars(art.hashText(cfg.gameName), dpr).map((layer) => ({
          ...layer,
          pattern: ctx.createPattern(layer.tile, "repeat"),
        }));
      }
      if (vw && vh) paintSky();
      if (map && !texturesReady) paintTextures();
    } else {
      freeEffects();
    }
    panel.setAnimated();
  }

  for (const box of root.querySelectorAll("[data-galaxy-option]")) {
    box.checked = options[box.dataset.galaxyOption];
    box.addEventListener("change", () => {
      const key = box.dataset.galaxyOption;
      options[key] = box.checked;
      if (key === "effects") {
        canSwitchOff = false;
        try {
          localStorage.setItem(EFFECTS_KEY, options.effects ? "1" : "0");
        } catch (e) {}
        setEffects(options.effects);
      }
      requestDraw();
    });
  }

  // ---------------------------------------------------------------- date slider
  let pendingDays = null;
  if (slider) {
    slider.addEventListener("input", (e) => {
      if (!map) return;
      const first = pendingDays === null;
      pendingDays = Number(e.target.value);
      if (!first) return;
      requestAnimationFrame(() => {
        const days = pendingDays;
        pendingDays = null;
        const isOther = applyDate(days);
        showSelection(selectedIndex);
        if (isOther) draw();
      });
    });
  }

  // ---------------------------------------------------------------- timelapse export
  const VIDEO_BITS_PER_SECOND = 10e6;
  const KEY_FRAME_INTERVAL = 2000; // ms of video: seeking decodes at most this much
  const MAX_QUEUED_FRAMES = 4; // frames that wait for the encoder
  // VP9, 8 bit, up to 4096 x 2176 at 60 frames per second. (VP8 cannot store the color range that Chromium
  // encodes a canvas with, its videos are too dark.)
  const VIDEO_CODEC = "vp09.00.51.08";
  const RECORDER_TYPES = ["video/webm;codecs=vp9", "video/webm", "video/mp4"];

  // some encoders need even sizes
  const videoSize = () => ({ width: canvas.width & ~1, height: canvas.height & ~1 });

  // The settings for a VideoEncoder, or null if this browser has no encoder for them. There is none on pages
  // opened over http from another computer.
  async function findEncoder({ width, height }, frameMs) {
    if (!window.VideoEncoder) return null;
    const config = {
      codec: VIDEO_CODEC,
      width,
      height,
      bitrate: VIDEO_BITS_PER_SECOND,
      framerate: 1000 / frameMs,
    };
    try {
      return (await VideoEncoder.isConfigSupported(config)).supported ? config : null;
    } catch (err) {
      return null; // the browser does not know such settings
    }
  }

  // Lets the page handle input and draw. Unlike timers, messages are not slowed down in a hidden tab.
  const yieldChannel = new MessageChannel();
  function yieldToPage() {
    return new Promise((resolve) => {
      yieldChannel.port1.onmessage = resolve;
      yieldChannel.port2.postMessage(null);
    });
  }

  // Encodes the frames as fast as they can be drawn.
  async function encodeTimelapse(config, video, drawFrame, days, frameMs, isStopped) {
    const frames = [];
    let failure = null;
    let wake = () => {};
    const encoder = new VideoEncoder({
      output: (chunk) => {
        const data = new Uint8Array(chunk.byteLength);
        chunk.copyTo(data);
        frames.push({ time: Math.round(chunk.timestamp / 1000), key: chunk.type === "key", data });
      },
      error: (err) => {
        failure = err;
        wake();
      },
    });
    encoder.ondequeue = () => wake();
    try {
      encoder.configure(config);
      const keyFrameEvery = Math.max(1, Math.round(KEY_FRAME_INTERVAL / frameMs));
      for (let i = 0; i < days.length && (i === 0 || !isStopped()); i++) {
        drawFrame(i);
        const frame = new VideoFrame(video, { timestamp: i * frameMs * 1000, duration: frameMs * 1000 });
        try {
          encoder.encode(frame, { keyFrame: i % keyFrameEvery === 0 });
        } finally {
          frame.close();
        }
        await yieldToPage();
        while (encoder.encodeQueueSize > MAX_QUEUED_FRAMES && !failure) {
          await new Promise((resolve) => (wake = resolve));
        }
        if (failure) throw failure;
      }
      await encoder.flush();
    } finally {
      if (encoder.state !== "closed") encoder.close();
    }
    return new Blob(webmFile({ width: config.width, height: config.height, frameMs }, frames), { type: "video/webm" });
  }

  // The fallback: plays the frames into a MediaRecorder. This takes as long as the video, and the browser
  // slows it down in a hidden tab.
  async function recordTimelapse(video, drawFrame, days, frameMs, isStopped) {
    drawFrame(0);
    const recorder = new MediaRecorder(video.captureStream(), {
      mimeType: RECORDER_TYPES.find((type) => MediaRecorder.isTypeSupported(type)),
      videoBitsPerSecond: VIDEO_BITS_PER_SECOND,
    });
    const chunks = [];
    recorder.ondataavailable = (e) => chunks.push(e.data);
    const finished = new Promise((resolve, reject) => {
      recorder.onstop = resolve;
      recorder.onerror = (e) => reject(e.error);
    });
    recorder.start();
    const startTime = performance.now();
    for (let i = 1; ; i++) {
      await new Promise((resolve) => setTimeout(resolve, startTime + i * frameMs - performance.now()));
      if (i === days.length || isStopped()) break;
      drawFrame(i);
    }
    recorder.stop();
    await finished;
    return new Blob(chunks, { type: recorder.mimeType });
  }

  // Makes a video of the map with the current section and size. `isStopped` ends it early.
  async function exportTimelapse(days, frameMs, onProgress, isStopped) {
    const video = document.createElement("canvas");
    Object.assign(video, videoSize());
    const vctx = video.getContext("2d");
    const drawFrame = (i) => {
      applyDate(days[i]);
      slider.value = days[i];
      draw();
      vctx.drawImage(canvas, 0, 0);
      vctx.font = `${16 * dpr}px ${SYSTEM_FONT}`;
      vctx.fillStyle = "rgb(205,214,228)";
      vctx.fillText(daysToDate(days[i]), 16 * dpr, video.height - 16 * dpr);
      onProgress((i + 1) / days.length);
    };
    const config = await findEncoder(video, frameMs);
    showTimelapseHint(config);
    return config
      ? encodeTimelapse(config, video, drawFrame, days, frameMs, isStopped)
      : recordTimelapse(video, drawFrame, days, frameMs, isStopped);
  }

  // Only the fallback needs a visible tab.
  function showTimelapseHint(encoderConfig) {
    document.getElementById("galaxy-timelapse-hint").hidden = !encoderConfig;
    document.getElementById("galaxy-timelapse-hint-visible").hidden = Boolean(encoderConfig);
  }

  function download(blob, name) {
    const link = document.createElement("a");
    link.href = URL.createObjectURL(blob);
    link.download = name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 60000);
  }

  let recording = false;
  let refreshAfterRecording = false;

  function setUpTimelapse(form) {
    const { start, end, step, frame_time: frameTime } = form.elements;
    const button = form.querySelector("button");
    const buttonLabel = button.textContent;
    const progress = form.querySelector("progress");
    const message = form.querySelector("[role=alert]");
    let stopped = false;
    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (recording) {
        stopped = true;
        return;
      }
      if (!map) return;
      const from = dateToDays(start.value);
      const to = dateToDays(end.value);
      message.textContent = from < to ? "" : labels.wrongDates;
      if (from >= to) return;
      recording = true;
      stopped = false;
      button.textContent = labels.stopRecording;
      progress.value = 0;
      progress.hidden = false;
      try {
        const video = await exportTimelapse(
          timelapseDays(from, to, Number(step.value)),
          Number(frameTime.value),
          (part) => (progress.value = part),
          () => stopped
        );
        const extension = video.type.startsWith("video/mp4") ? "mp4" : "webm";
        download(video, `${cfg.gameName}-${start.value}-${end.value}.${extension}`);
      } catch (err) {
        console.error("Timelapse export failed", err);
        message.textContent = labels.notSupported;
      }
      recording = false;
      requestDraw();
      progress.hidden = true;
      button.textContent = buttonLabel;
      if (refreshAfterRecording) refresh();
    });
  }
  setUpTimelapse(document.getElementById("galaxy-timelapse-form"));

  // ---------------------------------------------------------------- load
  // Takes over a payload. Returns whether the systems are the same as before.
  function prepare(payload) {
    // the systems hardly ever change during a game, and most countries keep their shape
    const hasSameSystems = map !== null && isSame(map.xy, payload.xy) && isSame(map.lanes, payload.lanes);
    const prevCountries = map ? map.countries : null;
    const oldKeys = countryKeys;
    // without these, applyDate() has nothing new to draw if the owners are the same
    const hasSameSigns =
      hasSameSystems && ["stars", "capitals", "bypasses"].every((key) => JSON.stringify(map[key]) === JSON.stringify(payload[key]));
    const oldOwners = hasSameSigns ? ownerIdx : null;
    const oldShapes = new Map(hasSameSystems ? countryKeys.map((key, c) => [key, shapes[c]]) : []);
    map = payload;
    n = map.names.length;
    sx = new Float64Array(n);
    sy = new Float64Array(n);
    for (let i = 0; i < n; i++) {
      sx[i] = map.xy[2 * i];
      sy[i] = map.xy[2 * i + 1];
    }
    if (!hasSameSystems) territory = geometry.buildTerritory(sx, sy, map.lanes);
    R = territory.radius;
    countryKeys = Object.keys(map.countries).map(Number);
    shapes = countryKeys.map((key) => oldShapes.get(key) || null);
    keyToIndex = new Map(countryKeys.map((k, i) => [k, i]));
    const hasSameCountries =
      hasSameSystems &&
      prevCountries !== null &&
      countryKeys.length === oldKeys.length &&
      countryKeys.every(
        (k, i) =>
          k === oldKeys[i] &&
          prevCountries[k][0] === payload.countries[k][0] &&
          isSame(prevCountries[k][1], payload.countries[k][1])
      );
    ownerIdx = hasSameCountries ? oldOwners : null;
    countryInfo = countryKeys.map((k) => {
      const [name, flagColor, id] = map.countries[k];
      const color = mapColor(flagColor);
      const white = [255, 255, 255];
      const bright = mix(color, white, 0.25);
      return {
        name: name.replace(/\s\(\d+\)$/, ""), // without the in-game ID
        id,
        fill: rgb(color, 0.2),
        glow: rgb(color, GLOW_OPACITY),
        border: rgb(bright, 0.75),
        lane: rgb(mix(color, white, 0.3), 0.37),
        bright: rgb(bright),
        brightRgb: bright,
        label: rgb(mix(color, white, 0.7)),
      };
    });
    systemInfo = Array.from({ length: n }, (_, i) => ({
      stars: placeStars(i),
      bypass: null,
      isSpecial: false,
    }));
    for (const [i, kind, network, isActive] of map.bypasses) systemInfo[i].bypass = { kind, network, isActive };
    for (const info of systemInfo) {
      info.isSpecial = info.stars.length > 1 || ["black_hole", "pulsar", "neutron", "rift"].includes(info.stars[0].type);
    }
    selectedIndex = map.sysids.indexOf(selectedSystem);
    return hasSameSystems;
  }

  // Stars of the same type and scale share a look; black holes have none, they are drawn on their own.
  function starLook(type, scale) {
    if (type === "black_hole") return null;
    const key = `${type},${scale}`;
    if (!starLooks.has(key)) {
      starLooks.set(key, { star: STARS[type], scale, places: [], picture: art.newCanvas(1, 1), paintedFor: null });
    }
    return starLooks.get(key);
  }

  // The stars of a system, at offsets in units of R.
  function placeStars(i) {
    const types = starTypes(map.stars[i]);
    if (types.length === 1) return [{ type: types[0], dx: 0, dy: 0, look: starLook(types[0], STARS[types[0]].scale) }];
    const distance = types.length > 2 ? 0.11 : 0.09;
    return types.map((type, k) => {
      const angle = (2 * Math.PI * k) / types.length + (i % 7);
      const look = starLook(type, 0.8 * STARS[type].scale);
      return { type, dx: distance * Math.cos(angle), dy: distance * Math.sin(angle), look };
    });
  }

  function paintDust() {
    const scale = Math.min(baseScale * dpr, 2048 / Math.max(haze.x1 - haze.x0, haze.y1 - haze.y0));
    dustPicture = art.dustPicture(dust, haze, scale, scale / baseScale);
  }

  // Paints the haze, dust and nebulae, one after the other between frames: this takes a while. They only
  // change with the systems.
  async function paintTextures() {
    const systems = territory;
    const seed = art.hashText(cfg.gameName);
    const nextTask = () => new Promise((resolve) => setTimeout(resolve));
    nebulae = map.nebulae.map(([name, x, y, radius]) => ({
      name,
      spacedName: Array.from(name.toUpperCase()).join("\u2009"),
      x,
      y,
      radius,
      color: rgb(mix(art.nebulaColor(name), [255, 255, 255], 0.55)),
      image: null,
    }));
    if (!options.effects) {
      texturesReady = false;
      return;
    }
    texturesReady = true;
    dust = art.dustStars(territory, seed);
    await nextTask();
    if (!options.effects || territory !== systems) return;
    if (n) {
      haze = art.galacticHaze(territory, seed);
      paintDust();
    }
    requestDraw();
    for (const nebula of nebulae) {
      await nextTask();
      if (!options.effects || territory !== systems) return; // there is a new map
      nebula.image = art.nebulaCloud(nebula.name);
      requestDraw();
    }
  }

  // The slider and the end of the timelapse follow the latest date if they were there.
  function setLatestDate(days) {
    const end = document.getElementById("galaxy-timelapse-form").elements.end;
    if (end.value === daysToDate(latestDays)) end.value = daysToDate(days);
    const follow = Number(slider.value) >= latestDays;
    latestDays = days;
    slider.max = days;
    if (follow) slider.value = days;
  }

  let etag = null; // of the payload on screen
  let mapText = null; // the payload without its date

  // The date of the map from the server and the map itself, if it is another one than on the screen.
  async function load() {
    const res = await fetch(cfg.mapUrl);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const newTag = res.headers.get("ETag");
    if (newTag && newTag === etag) return {};
    const text = await res.text();
    etag = newTag;
    // most imports only bring a new date
    const textWithoutDate = text.replace(/"date":\d+/, "");
    if (textWithoutDate === mapText) return { date: Number(/"date":(\d+)/.exec(text)[1]) };
    mapText = textWithoutDate;
    const payload = JSON.parse(text);
    return { date: payload.date, payload };
  }

  async function init() {
    const { date, payload } = await load();
    setLatestDate(date);
    prepare(payload);
    resize();
    if (!fitted && vw && vh) firstView();
    applyDate(Number(slider.value));
    draw();
    if (loadingEl) loadingEl.style.display = "none";
    paintTextures();
  }

  // The rail collapse (and any layout change) resizes the stage without a window resize.
  new ResizeObserver(resize).observe(stage);
  window.addEventListener("resize", resize);
  resize();
  // after resize(): whether there is an encoder depends on the size of the video
  const { frame_time: initialFrameTime } = document.getElementById("galaxy-timelapse-form").elements;
  findEncoder(videoSize(), Number(initialFrameTime.value)).then(showTimelapseHint);

  let loading = init().catch((err) => {
    console.error("Galaxy map failed to load", err);
    if (loadingEl) loadingEl.textContent = labels.loadFailed;
  });

  // After an import: the new map with the same section, selection and, unless it is the latest, date.
  async function update() {
    if (!map) return; // it could not be loaded
    const { date, payload } = await load();
    if (date === undefined) return;
    if (recording) {
      // the export needs the map that it started with
      refreshAfterRecording = true;
      etag = mapText = null;
      return;
    }
    setLatestDate(date);
    if (payload && !prepare(payload)) paintTextures();
    const isOther = applyDate(Number(slider.value));
    showSelection(selectedIndex);
    panel.reload();
    if (!isOther) return;
    if (tooltipAt) showTooltip(tooltipAt.left, tooltipAt.top);
    draw();
  }

  function refresh() {
    refreshAfterRecording = recording;
    if (recording) return;
    loading = loading.then(update).catch((err) => console.error("Refreshing the galaxy map failed", err));
  }
  document.addEventListener("dashboard:imported", refresh); // live.js
})();
