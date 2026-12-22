/* Galaxy map renderer (Canvas2D).
 *
 * The whole map arrives as one cached JSON payload (see galaxy_payload.py for its layout):
 * geometry, the changes of ownership per system and the visible countries. Everything that
 * depends on the selected date (who owns which system, territory colours, hyperlane
 * colours, borders, empire labels) is resolved here, so moving the date slider needs no
 * network request and only redraws the canvas. The timelapse export draws the map from one date
 * to another and encodes it with WebCodecs, or records it with a MediaRecorder where that is missing.
 */
(function () {
  "use strict";

  const root = document.querySelector(".galaxy-page");
  if (!root) return;

  const cfg = JSON.parse(root.dataset.galaxyConfig);
  const { daysToDate, dateToDays, ownerAt, timelapseDays } = window.dashboardLogic; // logic.js

  // Translated texts from galaxy_map.html, with English fallbacks.
  const labels = Object.assign(
    {
      selectedSystem: "Selected system: %(system)s (%(owner)s)",
      unclaimed: "Unclaimed",
      loadFailed: "Failed to load galaxy map.",
      stopRecording: "Stop and Save",
      wrongDates: "Start date must be before end date.",
      notSupported: "This browser cannot record videos.",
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

  // --- theme colors (kept in sync with assets/theme.css) ---
  const UNOWNED_DOT = "rgb(150,160,156)";
  const HYPERLANE_OWNED_ALPHA = 150 / 255;
  const HYPERLANE_FAINT = "rgba(90,110,104," + 70 / 255 + ")";
  const BORDER_COLOR = "rgba(235,238,236," + 230 / 255 + ")";
  const FILL_ALPHA = 48 / 255;
  const SYS_LABEL_COLOR = "rgb(223,230,227)";
  const SYS_LABEL_BG = "rgba(20,25,25," + 170 / 255 + ")";
  const COUNTRY_LABEL_BG = "rgba(10,14,14," + 150 / 255 + ")";

  // Label visibility is tiered by how far you've zoomed past the initial "fit"
  // zoom (dz, in powers of two), so it behaves the same regardless of galaxy size.
  //   country labels: shown from COUNTRY_DZOOM_MIN up (hidden when zoomed out
  //                   very far, where they'd pile into an unreadable heap).
  //   system labels:  owned-only from +OWNED, then every system from +ALL.
  const COUNTRY_DZOOM_MIN = -0.8;
  const LABEL_DZOOM_OWNED = 1.5;
  const LABEL_DZOOM_ALL = 3.0;

  // Label size on screen: pxAtFit * 2^dz, clamped to a readable range.
  const SYS_LABEL_PX_AT_FIT = 4.5;
  const SYS_LABEL_PX = [9, 26];
  const COUNTRY_LABEL_PX_AT_FIT = 15;
  const COUNTRY_LABEL_PX = [12, 23];

  const DOT_RADIUS = 2.5; // px
  const PICK_RADIUS = 8; // px, forgiving hover/click target around the small dots
  const MIN_DZOOM = -2;
  const MAX_DZOOM = 10;

  const stage = root.querySelector(".galaxy-stage");
  const canvas = document.getElementById("galaxy-canvas");
  const ctx = canvas.getContext("2d");
  const tooltip = document.getElementById("galaxy-tooltip");
  const loadingEl = document.getElementById("galaxy-loading");
  const dateLabel = document.getElementById("galaxy-date-label");
  const slider = document.getElementById("galaxy-date-slider");
  const selectionEl = document.getElementById("galaxy-selection");
  const fontFamily = getComputedStyle(document.body).fontFamily || "sans-serif";

  // ---------------------------------------------------------------- data
  let map = null; // the payload
  let n = 0; // number of systems
  let sx = null; // Float64Array: system x
  let sy = null;
  let countryKeys = []; // country index -> in-game country key
  let countryInfo = []; // country index -> {name, id, rgb, fill, lane, solid, bright}
  let keyToIndex = new Map(); // in-game key -> country index

  // per date
  let ownerIdx = null; // Int32Array: country index per system, -1 unclaimed
  let fillPaths = []; // Path2D per country
  let lanePaths = []; // Path2D per country (lanes whose ends share this owner)
  let faintLanes = null; // Path2D of the other lanes
  let borderPath = null;
  let dotsByCountry = []; // arrays of system indices per country
  let unownedDots = [];
  let countryLabels = []; // {name, x, y, color}
  let latestDays = cfg.maxDate; // the end of the slider
  let selectedSystem = null; // database ID

  // view: world point at the canvas centre, and pixels per world unit
  let view = { cx: 0, cy: 0, scale: 1 };
  let baseScale = 1;
  let vw = 0; // CSS pixel size of the canvas
  let vh = 0;
  let dpr = 1;
  let fitted = false;

  // ---------------------------------------------------------------- per date
  function brighten(rgb, t) {
    const c = rgb.map((v) => Math.round(v + (255 - v) * t));
    return `rgb(${c[0]},${c[1]},${c[2]})`;
  }

  function applyDate(days) {
    const { owners, terr, verts, ridges, lanes } = map;
    const nc = countryKeys.length;

    ownerIdx = new Int32Array(n);
    for (let i = 0; i < n; i++) {
      const key = ownerAt(owners[i], days);
      ownerIdx[i] = key === null ? -1 : keyToIndex.get(key);
    }

    fillPaths = new Array(nc);
    lanePaths = new Array(nc);
    dotsByCountry = new Array(nc);
    for (let c = 0; c < nc; c++) dotsByCountry[c] = [];
    unownedDots = [];
    const sumX = new Float64Array(nc);
    const sumY = new Float64Array(nc);
    const count = new Int32Array(nc);

    for (let i = 0; i < n; i++) {
      const c = ownerIdx[i];
      if (c < 0) {
        unownedDots.push(i);
        continue;
      }
      dotsByCountry[c].push(i);
      sumX[c] += sx[i];
      sumY[c] += sy[i];
      count[c] += 1;
      const poly = terr[i];
      if (poly.length < 3) continue;
      let p = fillPaths[c];
      if (!p) p = fillPaths[c] = new Path2D();
      p.moveTo(verts[2 * poly[0]], verts[2 * poly[0] + 1]);
      for (let k = 1; k < poly.length; k++) p.lineTo(verts[2 * poly[k]], verts[2 * poly[k] + 1]);
      p.closePath();
    }

    faintLanes = new Path2D();
    for (let j = 0; j < lanes.length; j += 2) {
      const a = lanes[j];
      const b = lanes[j + 1];
      const ca = ownerIdx[a];
      let p = faintLanes;
      if (ca >= 0 && ca === ownerIdx[b]) p = lanePaths[ca] || (lanePaths[ca] = new Path2D());
      p.moveTo(sx[a], sy[a]);
      p.lineTo(sx[b], sy[b]);
    }

    borderPath = new Path2D();
    for (let j = 0; j < ridges.length; j += 4) {
      const a = ridges[j];
      const b = ridges[j + 1];
      const oa = a >= 0 ? ownerIdx[a] : -1;
      const ob = b >= 0 ? ownerIdx[b] : -1;
      if (oa === ob) continue;
      const v1 = ridges[j + 2];
      const v2 = ridges[j + 3];
      borderPath.moveTo(verts[2 * v1], verts[2 * v1 + 1]);
      borderPath.lineTo(verts[2 * v2], verts[2 * v2 + 1]);
    }

    countryLabels = [];
    for (let c = 0; c < nc; c++) {
      if (!count[c]) continue;
      countryLabels.push({
        name: countryInfo[c].name,
        x: sumX[c] / count[c],
        y: sumY[c] / count[c],
        color: countryInfo[c].bright,
      });
    }

    if (dateLabel) dateLabel.textContent = daysToDate(days);
  }

  // ---------------------------------------------------------------- view
  function fitView() {
    if (n === 0) {
      baseScale = 1;
      view = { cx: 0, cy: 0, scale: 1 };
      return;
    }
    let minX = Infinity,
      maxX = -Infinity,
      minY = Infinity,
      maxY = -Infinity;
    for (let i = 0; i < n; i++) {
      if (sx[i] < minX) minX = sx[i];
      if (sx[i] > maxX) maxX = sx[i];
      if (sy[i] < minY) minY = sy[i];
      if (sy[i] > maxY) maxY = sy[i];
    }
    if (!Number.isFinite(minX)) {
      baseScale = 1;
      view = { cx: 0, cy: 0, scale: 1 };
      return;
    }
    const w = Math.max(maxX - minX, 1);
    const h = Math.max(maxY - minY, 1);
    // Fit with a small margin (2^-0.15).
    baseScale = Math.min((vw || 800) / w, (vh || 800) / h) * Math.pow(2, -0.15);
    view = { cx: (minX + maxX) / 2, cy: (minY + maxY) / 2, scale: baseScale };
  }

  const dz = () => Math.log2(view.scale / baseScale);

  function clampScale(s) {
    return Math.min(Math.max(s, baseScale * Math.pow(2, MIN_DZOOM)), baseScale * Math.pow(2, MAX_DZOOM));
  }

  const toScreenX = (x) => (x - view.cx) * view.scale + vw / 2;
  const toScreenY = (y) => vh / 2 - (y - view.cy) * view.scale;

  function zoomAt(px, py, factor) {
    const next = clampScale(view.scale * factor);
    const wx = view.cx + (px - vw / 2) / view.scale;
    const wy = view.cy - (py - vh / 2) / view.scale;
    view.scale = next;
    view.cx = wx - (px - vw / 2) / next;
    view.cy = wy + (py - vh / 2) / next;
  }

  function panBy(dx, dy) {
    view.cx -= dx / view.scale;
    view.cy += dy / view.scale;
  }

  // ---------------------------------------------------------------- drawing
  let drawQueued = false;
  function requestDraw() {
    if (drawQueued) return;
    drawQueued = true;
    requestAnimationFrame(() => {
      drawQueued = false;
      draw();
    });
  }

  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi);

  function draw() {
    if (!map || !vw || !vh) return;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);

    // world space (y up)
    const s = view.scale;
    ctx.setTransform(dpr * s, 0, 0, -dpr * s, dpr * (vw / 2 - view.cx * s), dpr * (vh / 2 + view.cy * s));
    for (let c = 0; c < fillPaths.length; c++) {
      if (!fillPaths[c]) continue;
      ctx.fillStyle = countryInfo[c].fill;
      ctx.fill(fillPaths[c]);
    }
    ctx.lineWidth = 1 / s;
    ctx.lineCap = "round";
    ctx.strokeStyle = HYPERLANE_FAINT;
    ctx.stroke(faintLanes);
    for (let c = 0; c < lanePaths.length; c++) {
      if (!lanePaths[c]) continue;
      ctx.strokeStyle = countryInfo[c].lane;
      ctx.stroke(lanePaths[c]);
    }
    ctx.lineCap = "butt";
    ctx.lineWidth = 1.2 / s;
    ctx.strokeStyle = BORDER_COLOR;
    ctx.stroke(borderPath);

    // screen space
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const r = DOT_RADIUS;
    const dot = (list) => {
      ctx.beginPath();
      for (const i of list) {
        const x = toScreenX(sx[i]);
        const y = toScreenY(sy[i]);
        if (x < -10 || y < -10 || x > vw + 10 || y > vh + 10) continue;
        ctx.moveTo(x + r, y);
        ctx.arc(x, y, r, 0, 6.2832);
      }
      ctx.fill();
    };
    ctx.fillStyle = UNOWNED_DOT;
    dot(unownedDots);
    for (let c = 0; c < dotsByCountry.length; c++) {
      ctx.fillStyle = countryInfo[c].solid;
      dot(dotsByCountry[c]);
    }

    drawLabels();
  }

  function drawLabels() {
    const d = dz();
    const zoomFactor = Math.pow(2, d);
    ctx.textBaseline = "middle";

    if (d >= LABEL_DZOOM_OWNED) {
      const all = d >= LABEL_DZOOM_ALL;
      const px = clamp(SYS_LABEL_PX_AT_FIT * zoomFactor, SYS_LABEL_PX[0], SYS_LABEL_PX[1]);
      ctx.font = `${px}px ${fontFamily}`;
      ctx.textAlign = "left";
      const padX = 3;
      const padY = 1;
      for (let i = 0; i < n; i++) {
        if (!all && ownerIdx[i] < 0) continue;
        const x = toScreenX(sx[i]);
        const y = toScreenY(sy[i]);
        if (x < -200 || y < -20 || x > vw + 20 || y > vh + 20) continue;
        const text = map.names[i];
        const w = ctx.measureText(text).width;
        ctx.fillStyle = SYS_LABEL_BG;
        ctx.fillRect(x + 7 - padX, y - px / 2 - padY, w + 2 * padX, px + 2 * padY);
        ctx.fillStyle = SYS_LABEL_COLOR;
        ctx.fillText(text, x + 7, y);
      }
    }

    if (d >= COUNTRY_DZOOM_MIN) {
      const px = clamp(COUNTRY_LABEL_PX_AT_FIT * zoomFactor, COUNTRY_LABEL_PX[0], COUNTRY_LABEL_PX[1]);
      ctx.font = `bold ${px}px ${fontFamily}`;
      ctx.textAlign = "center";
      const padX = 5;
      const padY = 2;
      for (const label of countryLabels) {
        const x = toScreenX(label.x);
        const y = toScreenY(label.y);
        if (x < -300 || y < -20 || x > vw + 300 || y > vh + 20) continue;
        const w = ctx.measureText(label.name).width;
        ctx.fillStyle = COUNTRY_LABEL_BG;
        ctx.fillRect(x - w / 2 - padX, y - px / 2 - padY, w + 2 * padX, px + 2 * padY);
        ctx.fillStyle = label.color;
        ctx.fillText(label.name, x, y);
      }
    }
  }

  // ---------------------------------------------------------------- sizing
  function resize() {
    const rect = stage.getBoundingClientRect();
    const w = Math.round(rect.width);
    const h = Math.round(rect.height);
    const ratio = window.devicePixelRatio || 1;
    if (w === vw && h === vh && ratio === dpr) return;
    const first = !vw || !vh;
    vw = w;
    vh = h;
    dpr = ratio;
    canvas.width = Math.max(1, Math.round(vw * dpr));
    canvas.height = Math.max(1, Math.round(vh * dpr));
    canvas.style.width = vw + "px";
    canvas.style.height = vh + "px";
    if (map && vw && vh) {
      if (!fitted || first) {
        fitView();
        fitted = true;
      }
      requestDraw();
    }
  }

  // ---------------------------------------------------------------- picking
  function nearestSystem(px, py) {
    let best = -1;
    let bestD = PICK_RADIUS * PICK_RADIUS;
    for (let i = 0; i < n; i++) {
      const dx = toScreenX(sx[i]) - px;
      if (dx > PICK_RADIUS || dx < -PICK_RADIUS) continue;
      const dy = toScreenY(sy[i]) - py;
      const d2 = dx * dx + dy * dy;
      if (d2 <= bestD) {
        bestD = d2;
        best = i;
      }
    }
    return best;
  }

  function ownerName(i) {
    const c = ownerIdx[i];
    return c >= 0 ? countryInfo[c].name : labels.unclaimed;
  }

  let tooltipAt = null; // {px, py} while it is shown
  function showTooltip(i, px, py) {
    tooltipAt = i < 0 ? null : { px, py };
    if (i < 0) {
      tooltip.style.display = "none";
      return;
    }
    tooltip.textContent = `${map.names[i]}\n${ownerName(i)}`;
    tooltip.style.display = "block";
    const w = tooltip.offsetWidth;
    const h = tooltip.offsetHeight;
    tooltip.style.left = Math.max(0, Math.min(px + 12, vw - w - 4)) + "px";
    tooltip.style.top = Math.max(0, Math.min(py + 12, vh - h - 4)) + "px";
  }

  function showSelection(i) {
    if (i < 0) return;
    selectedSystem = map.sysids[i];
    const sysHref = `${cfg.historyUrl}?system=${map.sysids[i]}`;
    const c = ownerIdx[i];
    let ownerHtml = escapeHtml(labels.unclaimed);
    if (c >= 0) {
      const ownerHref = `${cfg.historyUrl}?country=${countryInfo[c].id}`;
      ownerHtml = `<a class="textlink" href="${ownerHref}">${escapeHtml(countryInfo[c].name)}</a>`;
    }
    selectionEl.innerHTML = format(labels.selectedSystem, {
      system: `<a class="textlink" href="${sysHref}">${escapeHtml(map.names[i])}</a>`,
      owner: ownerHtml,
    });
  }

  // ---------------------------------------------------------------- input
  const pointers = new Map(); // pointerId -> {x, y}
  let dragMoved = 0;
  let pinchDist = 0;
  let velocity = { x: 0, y: 0, t: 0 };
  let inertiaFrame = 0;

  const localPos = (e) => {
    const rect = canvas.getBoundingClientRect();
    return { x: e.clientX - rect.left, y: e.clientY - rect.top };
  };

  function stopInertia() {
    if (inertiaFrame) cancelAnimationFrame(inertiaFrame);
    inertiaFrame = 0;
  }

  function startInertia(vx, vy) {
    stopInertia();
    let last = performance.now();
    const step = (now) => {
      const dt = Math.min(now - last, 50);
      last = now;
      panBy(vx * dt, vy * dt);
      const decay = Math.pow(0.995, dt);
      vx *= decay;
      vy *= decay;
      draw();
      if (Math.hypot(vx, vy) > 0.02) inertiaFrame = requestAnimationFrame(step);
      else inertiaFrame = 0;
    };
    inertiaFrame = requestAnimationFrame(step);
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
    showTooltip(-1);
  });

  canvas.addEventListener("pointermove", (e) => {
    const pos = localPos(e);
    if (!pointers.has(e.pointerId)) {
      // plain hover
      const i = nearestSystem(pos.x, pos.y);
      canvas.style.cursor = i >= 0 ? "pointer" : "grab";
      showTooltip(i, pos.x, pos.y);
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
      showSelection(nearestSystem(pos.x, pos.y));
    } else if (e.type === "pointerup") {
      const age = performance.now() - velocity.t;
      if (age < 60 && Math.hypot(velocity.x, velocity.y) > 0.1) startInertia(velocity.x, velocity.y);
    }
  }
  canvas.addEventListener("pointerup", endPointer);
  canvas.addEventListener("pointercancel", endPointer);
  canvas.addEventListener("pointerleave", () => {
    if (pointers.size === 0) showTooltip(-1);
  });

  canvas.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      stopInertia();
      const pos = localPos(e);
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1;
      zoomAt(pos.x, pos.y, Math.pow(2, (-e.deltaY * unit) / 300));
      showTooltip(-1);
      requestDraw();
    },
    { passive: false }
  );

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
        applyDate(days);
        draw();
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
    const background = getComputedStyle(stage).backgroundColor;
    const drawFrame = (i) => {
      applyDate(days[i]);
      slider.value = days[i];
      draw();
      vctx.fillStyle = background;
      vctx.fillRect(0, 0, video.width, video.height);
      vctx.drawImage(canvas, 0, 0);
      vctx.font = `${16 * dpr}px ${fontFamily}`;
      vctx.fillStyle = SYS_LABEL_COLOR;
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
      progress.hidden = true;
      button.textContent = buttonLabel;
      if (refreshAfterRecording) refresh();
    });
  }
  setUpTimelapse(document.getElementById("galaxy-timelapse-form"));

  // ---------------------------------------------------------------- load
  function prepare(payload) {
    map = payload;
    n = map.names.length;
    sx = new Float64Array(n);
    sy = new Float64Array(n);
    for (let i = 0; i < n; i++) {
      sx[i] = map.xy[2 * i];
      sy[i] = map.xy[2 * i + 1];
    }
    countryKeys = Object.keys(map.countries).map(Number);
    keyToIndex = new Map(countryKeys.map((k, i) => [k, i]));
    countryInfo = countryKeys.map((k) => {
      const [name, rgb, id] = map.countries[k];
      const [r, g, b] = rgb;
      return {
        name,
        id,
        rgb,
        fill: `rgba(${r},${g},${b},${FILL_ALPHA})`,
        lane: `rgba(${r},${g},${b},${HYPERLANE_OWNED_ALPHA})`,
        solid: `rgb(${r},${g},${b})`,
        bright: brighten(rgb, 0.55),
      };
    });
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

  // The map from the server, null if it is the one on screen.
  async function load() {
    const res = await fetch(cfg.mapUrl);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const newTag = res.headers.get("ETag");
    if (newTag && newTag === etag) return null;
    const payload = await res.json();
    etag = newTag;
    return payload;
  }

  async function init() {
    const payload = await load();
    setLatestDate(payload.date);
    prepare(payload);
    resize();
    if (!fitted && vw && vh) {
      fitView();
      fitted = true;
    }
    applyDate(Number(slider.value));
    draw();
    if (loadingEl) loadingEl.style.display = "none";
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
    const payload = await load();
    if (!payload) return;
    if (recording) {
      // the export needs the map that it started with
      refreshAfterRecording = true;
      etag = null;
      return;
    }
    setLatestDate(payload.date);
    prepare(payload);
    applyDate(Number(slider.value));
    showSelection(map.sysids.indexOf(selectedSystem));
    if (tooltipAt) showTooltip(nearestSystem(tooltipAt.px, tooltipAt.py), tooltipAt.px, tooltipAt.py);
    draw();
  }

  function refresh() {
    refreshAfterRecording = recording;
    if (recording) return;
    loading = loading.then(update).catch((err) => console.error("Refreshing the galaxy map failed", err));
  }
  document.addEventListener("dashboard:imported", refresh); // live.js
})();
