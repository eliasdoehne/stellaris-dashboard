/* Lightweight Canvas2D chart renderer for /timeline/ (replaces Dash + Plotly.js).
 *
 * Supports:
 *  - line charts (player highlighted in compact cards, subdued peers; full opacity in modal)
 *  - stacked area charts (with optional 100% normalization)
 *  - budget charts (positive stack above 0, negative stack below 0, white Net result line)
 *  - reversed Y-axis (victory-rank)
 *  - hover crosshair + tooltip ("YYYY.MM.DD: value - label")
 *  - click card header -> modal with interactive legend toggle & drag X-zoom (dblclick resets)
 *  - in-place tab navigation via shell.js's `_dashprivate_pushstate` event
 */
(function () {
  "use strict";

  const root = document.getElementById("tl-app");
  if (!root) return;

  const gameName = root.dataset.game;
  const apiBase = root.dataset.apiBase;
  const titleEl = document.getElementById("graph-tab-title");
  const gridEl = document.getElementById("tl-grid");
  const perspectiveEl = document.getElementById("country-perspective-dropdown");
  const normalizeEl = document.getElementById("normalize-stacked-toggle");
  const modal = document.getElementById("plot-modal");
  const modalBackdrop = document.getElementById("modal-backdrop");
  const modalClose = document.getElementById("modal-close");
  const modalTitle = document.getElementById("modal-title");
  const modalBody = document.getElementById("modal-body");

  const GRID_COLOR = "rgba(58,79,71,0.55)";
  const TEXT_DIM = "rgba(151,163,156,1)";
  const TEXT_MAIN = "rgba(217,217,217,1)";
  const ACCENT = "rgba(229,165,61,1)";
  const FONT = getComputedStyle(document.body).fontFamily || "system-ui, sans-serif";

  let currentPayload = null;
  let modalPlot = null;
  let modalHidden = new Set();
  let modalZoom = null; // [minIdx, maxIdx] or null

  const tooltip = document.createElement("div");
  tooltip.style.cssText =
    "position:fixed;display:none;z-index:2000;pointer-events:none;" +
    "background:rgba(16,22,21,0.94);border:1px solid rgba(58,79,71,0.9);" +
    "border-radius:6px;padding:6px 9px;color:#d9d9d9;font-size:12px;line-height:1.35;" +
    "max-width:300px;white-space:pre-line;box-shadow:0 4px 14px rgba(0,0,0,0.45);";
  document.body.appendChild(tooltip);

  function yearsToDate(y) {
    const days = Math.trunc(y * 360);
    const yo = Math.floor(days / 360);
    const rem = days - 360 * yo;
    const mo = Math.floor(rem / 30);
    const d = rem - 30 * mo + 1;
    const p = (v, w) => String(v).padStart(w, "0");
    return `${p(2200 + yo, 4)}.${p(1 + mo, 2)}.${p(d, 2)}`;
  }

  function fmtNum(v) {
    const a = Math.abs(v);
    if (a >= 1e6) return (v / 1e6).toFixed(2) + "M";
    if (a >= 1e4) return (v / 1e3).toFixed(1) + "K";
    if (a >= 100 || Math.abs(v - Math.round(v)) < 1e-6) return v.toFixed(0);
    return v.toFixed(2);
  }

  function rgba(rgb, a) {
    return `rgba(${rgb[0]},${rgb[1]},${rgb[2]},${a})`;
  }

  function getTabFromUrl() {
    const sp = new URLSearchParams(window.location.search);
    return sp.get("tab") || root.dataset.defaultTab || "Budget";
  }

  function computeStacks(plot, normalize, hidden) {
    const m = plot.dates.length;
    const isNorm = normalize && plot.style === "stacked";
    const posTotals = new Float64Array(m);
    const negTotals = new Float64Array(m);
    const stacks = new Map();

    const active = plot.series.filter((s) => !hidden.has(s.name + "|" + (s.stack || "")));
    if (isNorm) {
      for (const s of active) {
        if (!s.stack) continue;
        for (let i = 0; i < m; i++) {
          const v = s.values[i] || 0;
          if (s.stack === "pos") posTotals[i] += Math.abs(v);
          else negTotals[i] += Math.abs(v);
        }
      }
    }

    const laidOut = [];
    for (const s of active) {
      if (!s.stack) {
        laidOut.push({ s, base: null, top: s.values, isLine: true });
        continue;
      }
      const key = s.stack;
      let acc = stacks.get(key);
      if (!acc) {
        acc = new Float64Array(m);
        stacks.set(key, acc);
      }
      const base = new Float64Array(m);
      const top = new Float64Array(m);
      for (let i = 0; i < m; i++) {
        let v = s.values[i] || 0;
        if (isNorm) {
          const tot = key === "pos" ? posTotals[i] : negTotals[i];
          v = tot > 0 ? (100 * v) / tot : 0;
        }
        base[i] = acc[i];
        acc[i] += v;
        top[i] = acc[i];
      }
      laidOut.push({ s, base, top, isLine: false });
    }
    return { laidOut, isNorm };
  }

  function drawPlot(canvas, plot, opts) {
    const rect = canvas.parentElement.getBoundingClientRect();
    const w = Math.max(200, Math.round(rect.width));
    const h = Math.max(180, Math.round(opts.height || rect.height || 360));
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    canvas.style.width = w + "px";
    canvas.style.height = h + "px";
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const m = plot.dates.length;
    if (m === 0) {
      ctx.fillStyle = TEXT_DIM;
      ctx.font = `13px ${FONT}`;
      ctx.textAlign = "center";
      ctx.fillText("No data", w / 2, h / 2);
      return null;
    }

    const pad = opts.compact
      ? { t: 12, r: 14, b: 26, l: 48 }
      : { t: 24, r: 22, b: 40, l: 60 };
    const pw = Math.max(10, w - pad.l - pad.r);
    const ph = Math.max(10, h - pad.t - pad.b);

    const i0 = opts.zoom ? Math.max(0, opts.zoom[0]) : 0;
    const i1 = opts.zoom ? Math.min(m - 1, opts.zoom[1]) : m - 1;
    const xMin = 2200 + plot.dates[i0];
    const xMax = 2200 + plot.dates[i1];
    const xSpan = Math.max(xMax - xMin, 1e-6);

    const { laidOut, isNorm } = computeStacks(plot, opts.normalize, opts.hidden || new Set());

    let yMin = Infinity;
    let yMax = -Infinity;
    for (const item of laidOut) {
      for (let i = i0; i <= i1; i++) {
        const tv = item.top[i];
        if (tv !== null && tv !== undefined && !Number.isNaN(tv)) {
          if (tv < yMin) yMin = tv;
          if (tv > yMax) yMax = tv;
        }
        if (item.base) {
          const bv = item.base[i];
          if (bv < yMin) yMin = bv;
          if (bv > yMax) yMax = bv;
        }
      }
    }
    if (!Number.isFinite(yMin) || !Number.isFinite(yMax)) {
      yMin = 0;
      yMax = 1;
    }
    if (isNorm) {
      yMin = Math.min(0, yMin);
      yMax = Math.max(100, yMax);
    } else if (yMin === yMax) {
      yMin -= 1;
      yMax += 1;
    } else {
      const margin = (yMax - yMin) * 0.05;
      if (plot.style !== "line" || yMin > 0) yMin = Math.min(yMin, 0);
      yMax += margin;
      if (yMin < 0) yMin -= margin;
    }
    const ySpan = Math.max(yMax - yMin, 1e-9);

    const toX = (i) => pad.l + ((2200 + plot.dates[i] - xMin) / xSpan) * pw;
    const toY = (v) => {
      const frac = (v - yMin) / ySpan;
      return plot.y_reversed ? pad.t + frac * ph : pad.t + (1 - frac) * ph;
    };

    // Gridlines + Y ticks
    ctx.strokeStyle = GRID_COLOR;
    ctx.lineWidth = 1;
    ctx.fillStyle = TEXT_DIM;
    ctx.font = `11px ${FONT}`;
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    const yTicks = opts.compact ? 4 : 6;
    for (let t = 0; t <= yTicks; t++) {
      const v = yMin + (ySpan * t) / yTicks;
      const y = toY(v);
      ctx.beginPath();
      ctx.moveTo(pad.l, y);
      ctx.lineTo(pad.l + pw, y);
      ctx.stroke();
      ctx.fillText(isNorm ? v.toFixed(0) + "%" : fmtNum(v), pad.l - 6, y);
    }

    // X ticks
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    const xTicks = opts.compact ? 4 : 7;
    for (let t = 0; t <= xTicks; t++) {
      const yr = xMin + (xSpan * t) / xTicks;
      const x = pad.l + ((yr - xMin) / xSpan) * pw;
      ctx.fillText(Math.round(yr).toString(), x, pad.t + ph + 6);
    }

    // Clip plot area
    ctx.save();
    ctx.beginPath();
    ctx.rect(pad.l, pad.t, pw, ph);
    ctx.clip();

    const playerLbl = opts.playerLabel;
    const emphasize =
      opts.compact &&
      plot.style === "line" &&
      playerLbl &&
      laidOut.some((it) => it.s.name === playerLbl);

    // Areas first
    for (const item of laidOut) {
      if (item.isLine) continue;
      ctx.beginPath();
      for (let i = i0; i <= i1; i++) {
        const x = toX(i);
        const y = toY(item.top[i]);
        if (i === i0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      for (let i = i1; i >= i0; i--) {
        ctx.lineTo(toX(i), toY(item.base[i]));
      }
      ctx.closePath();
      ctx.fillStyle = rgba(item.s.color, 0.48);
      ctx.fill();
      ctx.strokeStyle = rgba(item.s.color, 0.9);
      ctx.lineWidth = 0.7;
      ctx.beginPath();
      for (let i = i0; i <= i1; i++) {
        const x = toX(i);
        const y = toY(item.top[i]);
        if (i === i0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }

    // Lines (draw emphasized player last so it sits on top)
    const lines = laidOut.filter((it) => it.isLine);
    if (emphasize) {
      lines.sort((a, b) => (a.s.name === playerLbl ? 1 : 0) - (b.s.name === playerLbl ? 1 : 0));
    }
    for (const item of lines) {
      const isPlayer = emphasize && item.s.name === playerLbl;
      const isNet = item.s.key === "__net__";
      ctx.strokeStyle = isNet
        ? "rgba(255,255,255,0.95)"
        : emphasize && !isPlayer
        ? rgba(item.s.color, 0.28)
        : rgba(item.s.color, 1.0);
      ctx.lineWidth = isPlayer ? 2.5 : isNet ? 1.8 : emphasize ? 1.0 : 1.7;
      ctx.beginPath();
      let pen = false;
      for (let i = i0; i <= i1; i++) {
        const v = item.top[i];
        if (v === null || v === undefined || Number.isNaN(v)) {
          pen = false;
          continue;
        }
        const x = toX(i);
        const y = toY(v);
        if (!pen) {
          ctx.moveTo(x, y);
          pen = true;
        } else {
          ctx.lineTo(x, y);
        }
      }
      ctx.stroke();
    }

    if (opts.hoverIdx !== undefined && opts.hoverIdx >= i0 && opts.hoverIdx <= i1) {
      const hx = toX(opts.hoverIdx);
      ctx.strokeStyle = ACCENT;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(hx, pad.t);
      ctx.lineTo(hx, pad.t + ph);
      ctx.stroke();
    }

    if (opts.dragBox) {
      ctx.fillStyle = "rgba(229,165,61,0.18)";
      const [ax, bx] = opts.dragBox;
      ctx.fillRect(Math.min(ax, bx), pad.t, Math.abs(bx - ax), ph);
    }

    ctx.restore();
    return { pad, pw, ph, i0, i1, xMin, xSpan, laidOut, isNorm };
  }

  function idxFromX(px, plot, geom) {
    const yr = geom.xMin + ((px - geom.pad.l) / geom.pw) * geom.xSpan - 2200;
    let lo = geom.i0;
    let hi = geom.i1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (plot.dates[mid] < yr) lo = mid + 1;
      else hi = mid;
    }
    if (lo > geom.i0 && Math.abs(plot.dates[lo - 1] - yr) < Math.abs(plot.dates[lo] - yr)) {
      return lo - 1;
    }
    return lo;
  }

  function attachHover(canvas, plot, getOpts, redraw) {
    let lastGeom = null;
    const setGeom = (g) => { lastGeom = g; };
    let dragStartX = null;

    canvas.addEventListener("pointermove", (e) => {
      if (!lastGeom) return;
      const rect = canvas.getBoundingClientRect();
      const px = e.clientX - rect.left;
      const py = e.clientY - rect.top;
      if (px < lastGeom.pad.l || px > lastGeom.pad.l + lastGeom.pw || py < lastGeom.pad.t || py > lastGeom.pad.t + lastGeom.ph) {
        tooltip.style.display = "none";
        if (dragStartX === null) redraw(undefined, null);
        return;
      }
      if (dragStartX !== null) {
        tooltip.style.display = "none";
        redraw(undefined, [dragStartX, px]);
        return;
      }
      const idx = idxFromX(px, plot, lastGeom);
      redraw(idx, null);
      const dateStr = yearsToDate(plot.dates[idx]);
      const lines = [dateStr];
      const entries = [];
      for (const s of plot.series) {
        const v = s.values[idx];
        if (v === null || v === undefined || Number.isNaN(v)) continue;
        if (plot.style !== "line" && v === 0) continue;
        entries.push({ name: s.name, v, key: s.key });
      }
      entries.sort((a, b) => Math.abs(b.v) - Math.abs(a.v));
      const shown = entries.slice(0, 12);
      for (const it of shown) {
        lines.push(`${fmtNum(it.v)} - ${it.name}`);
      }
      if (entries.length > shown.length) lines.push(`(+${entries.length - shown.length} more)`);
      tooltip.textContent = lines.join("\n");
      tooltip.style.display = "block";
      const tw = tooltip.offsetWidth;
      const th = tooltip.offsetHeight;
      tooltip.style.left = Math.min(window.innerWidth - tw - 8, e.clientX + 14) + "px";
      tooltip.style.top = Math.min(window.innerHeight - th - 8, e.clientY + 14) + "px";
    });

    canvas.addEventListener("pointerleave", () => {
      tooltip.style.display = "none";
      if (dragStartX === null) redraw(undefined, null);
    });

    if (getOpts().allowZoom) {
      canvas.addEventListener("pointerdown", (e) => {
        if (e.button !== 0 || !lastGeom) return;
        const rect = canvas.getBoundingClientRect();
        dragStartX = e.clientX - rect.left;
        canvas.setPointerCapture(e.pointerId);
      });
      canvas.addEventListener("pointerup", (e) => {
        if (dragStartX === null || !lastGeom) return;
        const rect = canvas.getBoundingClientRect();
        const endX = e.clientX - rect.left;
        const startX = dragStartX;
        dragStartX = null;
        if (Math.abs(endX - startX) > 12) {
          const a = idxFromX(Math.min(startX, endX), plot, lastGeom);
          const b = idxFromX(Math.max(startX, endX), plot, lastGeom);
          if (b > a) modalZoom = [a, b];
        }
        redraw(undefined, null);
      });
      canvas.addEventListener("dblclick", () => {
        modalZoom = null;
        redraw(undefined, null);
      });
    }
    return setGeom;
  }

  function openModal(plot) {
    modalPlot = plot;
    modalHidden = new Set();
    modalZoom = null;
    modalTitle.textContent = plot.title;
    modal.classList.remove("tl-modal--hidden");
    renderModal();
  }

  function closeModal() {
    modal.classList.add("tl-modal--hidden");
    modalPlot = null;
    tooltip.style.display = "none";
  }

  function renderModal() {
    if (!modalPlot) return;
    modalBody.innerHTML = "";
    const wrap = document.createElement("div");
    wrap.style.cssText = "display:flex;flex-direction:column;height:100%;gap:6px;";
    const canvasWrap = document.createElement("div");
    canvasWrap.style.cssText = "flex:1;min-height:0;position:relative;";
    const canvas = document.createElement("canvas");
    canvasWrap.appendChild(canvas);
    wrap.appendChild(canvasWrap);

    const legend = document.createElement("div");
    legend.style.cssText =
      "display:flex;flex-wrap:wrap;gap:6px 12px;max-height:110px;overflow:auto;padding:4px 8px;" +
      "border-top:1px solid var(--tl-border-soft);font-size:12px;";
    const seen = new Set();
    for (const s of modalPlot.series) {
      const idKey = s.name + "|" + (s.stack || "");
      if (seen.has(idKey)) continue;
      seen.add(idKey);
      const btn = document.createElement("button");
      btn.type = "button";
      btn.style.cssText =
        "display:inline-flex;align-items:center;gap:5px;background:none;border:none;color:" +
        TEXT_MAIN +
        ";cursor:pointer;padding:2px 4px;font-size:12px;";
      const sw = document.createElement("span");
      sw.style.cssText = `width:10px;height:10px;border-radius:2px;background:${rgba(s.color, 1)};display:inline-block;`;
      btn.appendChild(sw);
      btn.appendChild(document.createTextNode(s.name));
      btn.addEventListener("click", () => {
        if (modalHidden.has(idKey)) modalHidden.delete(idKey);
        else modalHidden.add(idKey);
        btn.style.opacity = modalHidden.has(idKey) ? "0.35" : "1";
        redrawModal();
      });
      legend.appendChild(btn);
    }
    wrap.appendChild(legend);
    modalBody.appendChild(wrap);

    let setGeom = null;
    const redrawModal = (hoverIdx, dragBox) => {
      const g = drawPlot(canvas, modalPlot, {
        compact: false,
        normalize: normalizeEl && normalizeEl.checked,
        hidden: modalHidden,
        zoom: modalZoom,
        hoverIdx,
        dragBox,
        playerLabel: currentPayload && currentPayload.player_label,
      });
      if (setGeom) setGeom(g);
    };
    setGeom = attachHover(canvas, modalPlot, () => ({ allowZoom: true }), redrawModal);
    redrawModal();
  }

  function renderGrid(payload) {
    currentPayload = payload;
    if (titleEl) titleEl.textContent = payload.title;
    gridEl.innerHTML = "";
    if (!payload.plots || payload.plots.length === 0) {
      const p = document.createElement("p");
      p.className = "tl-hint";
      p.textContent = "No data available for this tab.";
      gridEl.appendChild(p);
      return;
    }

    const norm = normalizeEl && normalizeEl.checked;
    for (const plot of payload.plots) {
      const card = document.createElement("div");
      card.className = "tl-card tl-plot-card";
      const header = document.createElement("div");
      header.className = "tl-plot-card__header";
      header.title = "Click to enlarge";
      const title = document.createElement("span");
      title.className = "tl-plot-card__title";
      title.textContent = plot.title;
      const exp = document.createElement("span");
      exp.className = "tl-expand-icon";
      exp.textContent = "⤢";
      header.appendChild(title);
      header.appendChild(exp);
      header.addEventListener("click", () => openModal(plot));

      const body = document.createElement("div");
      body.className = "tl-graph tl-graph--compact";
      body.style.cssText = "width:100%;height:300px;position:relative;";
      const canvas = document.createElement("canvas");
      body.appendChild(canvas);

      card.appendChild(header);
      card.appendChild(body);
      gridEl.appendChild(card);

      let setGeom = null;
      const redrawCard = (hoverIdx) => {
        const g = drawPlot(canvas, plot, {
          compact: true,
          height: 290,
          normalize: norm,
          hoverIdx,
          playerLabel: payload.player_label,
        });
        if (setGeom) setGeom(g);
      };
      setGeom = attachHover(canvas, plot, () => ({ allowZoom: false }), redrawCard);
      redrawCard();
    }
  }

  async function loadCountries() {
    if (!perspectiveEl) return;
    try {
      const res = await fetch(`${apiBase}/countries`);
      if (!res.ok) return;
      const opts = await res.json();
      perspectiveEl.innerHTML = "";
      for (const o of opts) {
        const el = document.createElement("option");
        el.value = o.value === null ? "" : String(o.value);
        el.textContent = o.label;
        perspectiveEl.appendChild(el);
      }
    } catch (e) {
      console.warn("Failed to load country options", e);
    }
  }

  let fetchSeq = 0;
  async function loadTab() {
    const seq = ++fetchSeq;
    const tab = getTabFromUrl();
    const params = new URLSearchParams({ tab });
    if (perspectiveEl && perspectiveEl.value !== "") {
      params.set("perspective", perspectiveEl.value);
    }
    if (normalizeEl && normalizeEl.checked) {
      params.set("normalize", "1");
    }
    if (titleEl) titleEl.textContent = tab;
    try {
      const res = await fetch(`${apiBase}/tab?${params.toString()}`);
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const payload = await res.json();
      if (seq !== fetchSeq) return;
      renderGrid(payload);
    } catch (e) {
      if (seq !== fetchSeq) return;
      gridEl.innerHTML = `<p class="tl-hint">Failed to load graphs (${e.message}).</p>`;
    }
  }

  if (perspectiveEl) perspectiveEl.addEventListener("change", loadTab);
  if (normalizeEl) normalizeEl.addEventListener("change", loadTab);
  if (modalClose) modalClose.addEventListener("click", closeModal);
  if (modalBackdrop) modalBackdrop.addEventListener("click", closeModal);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && modalPlot) closeModal();
  });
  window.addEventListener("_dashprivate_pushstate", loadTab);
  window.addEventListener("popstate", loadTab);
  window.addEventListener("resize", () => {
    if (currentPayload) renderGrid(currentPayload);
    if (modalPlot) renderModal();
  });

  loadCountries();
  loadTab();
})();
