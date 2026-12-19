#!/usr/bin/env node
/* Front-end benchmark: real server (waitress, production mode) + headless Chromium via Playwright.
 *
 * Usage (repository root):
 *   node tools/perf/frontend_bench.mjs [--output-dir output] [--game PREFIX] [--only SUBSTR]
 *        [--repeats 3] [--label NAME] [--out result.json] [--no-interactions] [--timeout 120]
 *        [--mem-limit-mb 4096] [--show-browser]
 *   node tools/perf/frontend_bench.mjs --compare a.json b.json [--only SUBSTR]
 *
 * For every game (a fresh server process per game, started from a generated config.yml that points
 * base_output_path at <output-dir>; no save monitoring) and every page of PAGES below:
 *   - visit 0 is the SERVER-COLD visit (the first request of this page after the server started;
 *     later pages profit from caches earlier pages filled, like in serve_bench.py),
 *   - then --repeats WARM visits; each visit uses a new browser context (cold browser cache).
 * Metrics per visit: DOMContentLoaded, load, "ready" (page-specific DOM predicate AND network idle,
 * see PAGES[].ready and IDLE_MS; the idle wait itself is not counted: ready = max(predicate time,
 * last network activity)), bytes transferred, request count, sum of long tasks, JS heap used,
 * plus console errors / failed or >=400 requests (reported, not hidden).
 * Interactions (see INTERACTIONS) measure click-to-rendered times inside an already open page.
 * A "blank" row (a tiny static asset loaded as a page) is the reference for the floor of the stack.
 *
 * The page list is declarative: edit PAGES / INTERACTIONS / the predicates at the top.
 * Resource limits: the server process runs under `prlimit --as` (--mem-limit-mb, 0 = off); a crashed
 * server or a visit exceeding --timeout is recorded as an error result of that page.
 */
import { createRequire } from "node:module";
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

// ------------------------------------------------------------------------- declarative page list
// path: {game} and {tab} are substituted; per: "game" (once per game), "tab" (for each graph tab),
// "none" (not game specific). ready: JS expression evaluated in the page (true = page rendered).
// ignoreNet: URLs matching this regex (polling) are not counted for the network-idle detection.
// Plotly charts of the former Dash page, or the uPlot charts of the Jinja page: graphs.js sets
// data-graphs-ready on #graph-grid once every chart of the tab is drawn (and clears it while loading).
const ALL_PLOTS_RENDERED =
  "(function(){var g=document.querySelectorAll('.js-plotly-plot');" +
  "if(g.length>0)return Array.prototype.every.call(g,function(p){return !!p.querySelector('.main-svg');});" +
  "var grid=document.getElementById('graph-grid');" +
  "return !!grid&&grid.hasAttribute('data-graphs-ready')&&grid.querySelectorAll('.uplot').length>0;})()";
const DOM_COMPLETE = "document.readyState==='complete'";
const POLLING = /\/activity\/(status|imports|chip)|\/import\/status/;
const IDLE_MS = 300; // no request in flight for this long = network idle

const PAGES = [
  { name: "blank (tiny static file)", group: "blank", path: "/assets/theme.css", per: "none", ready: DOM_COMPLETE },
  { name: "game index", group: "index", path: "/", per: "none", ready: DOM_COMPLETE },
  { name: "overview", group: "overview", path: "/overview/{game}", per: "game", ready: DOM_COMPLETE },
  { name: "graphs tab={tab}", group: "graphs", path: "/timeline/?game_name={game}&tab={tab}", per: "tab",
    ready: ALL_PLOTS_RENDERED },
  { name: "galaxy map", group: "galaxy", path: "/galaxy/{game}", per: "game",
    ready: "(function(){var l=document.getElementById('galaxy-loading');var c=(document.querySelector('#galaxy-canvas')||document.querySelector('#galaxy-deck canvas'));" +
      "return !!c&&c.width>0&&(!l||l.style.display==='none'||l.textContent.indexOf('fail')>=0);})()" },
  { name: "ledger", group: "ledger", path: "/history/{game}", per: "game", ready: DOM_COMPLETE },
  { name: "codex", group: "codex", path: "/codex/{game}", per: "game", ready: DOM_COMPLETE },
  { name: "activity", group: "activity", path: "/activity/{game}", per: "game", ready: DOM_COMPLETE, ignoreNet: POLLING },
];

// Interactions run on an open page. `open`: page path to open first. `steps` build (in the page)
// the action + completion predicate. Each returns {name, action, done} as JS source strings:
//   action : evaluated at t0 (performance.now taken right before); done: predicate polled per frame.
// A tab switch is done when the set of plot card titles differs from before the click and every plot
// is rendered (the page may reuse the grid's DOM nodes, so node identity is not a usable signal).
const GRID_SIG = "Array.prototype.map.call(document.querySelectorAll('.tl-plot-card__title'),function(e){return e.textContent;}).join('|')";
const GRID_STATE = "(function(){var s=" + GRID_SIG + ";return s!==''&&s!==window.__sig&&" + ALL_PLOTS_RENDERED + ";})()";
const MARK_OLD_GRID = "window.__sig=" + GRID_SIG;

function interactions(tabs) {
  const list = [];
  // graph tab switches through the shell's in-page navigation (no full page load)
  list.push({
    name: "graphs: switch tab (in page)", open: "/timeline/?game_name={game}&tab=" + encodeURIComponent(tabs[0]),
    openReady: ALL_PLOTS_RENDERED, group: "interact",
    steps: tabs.slice(1).map((t) => ({
      name: `graphs: switch to tab ${t}`,
      action: `${MARK_OLD_GRID};var a=document.querySelector('.subnav-link[data-graph-tab=${JSON.stringify(t)}]')||document.querySelector('a[data-graph-tab=${JSON.stringify(t)}]');a.click();`,
      done: GRID_STATE,
    })),
  });
  list.push({
    name: "graphs: enlarge plot modal", open: "/timeline/?game_name={game}&tab=" + encodeURIComponent(tabs[0]),
    openReady: ALL_PLOTS_RENDERED, group: "interact",
    steps: [{
      name: "graphs: open enlarged-plot modal",
      action: "document.querySelector('.tl-plot-card__header').click();",
      done: "(function(){var m=document.getElementById('plot-modal');return !!m&&m.className.indexOf('tl-modal--hidden')<0&&(!!m.querySelector('.main-svg')||!!m.querySelector('.uplot canvas'));})()",
    }],
  });
  list.push({
    name: "ledger", open: "/history/{game}", openReady: DOM_COMPLETE, group: "interact",
    steps: [
      { name: "ledger: load more years (pager)",
        action: "window.__n=document.querySelectorAll('.ledger-year').length;document.getElementById('ledger-pager').click();",
        done: "document.querySelectorAll('.ledger-year').length>window.__n", optional: "#ledger-pager" },
      { name: "ledger: expand a year (+ more)",
        action: "window.__more=document.querySelector('.ledger-more');window.__id=window.__more.id;window.__more.click();",
        done: "!document.querySelector('.ledger-more#'+window.__id)||document.querySelector('.ledger-year .ledger-fewer')!==null&&!window.__more.isConnected",
        optional: ".ledger-more" },
      { name: "ledger: search 'Emp' (type to results)",
        action: "var i=document.querySelector('.topsearch-input');i.closest('.topsearch').classList.add('is-open');i.focus();i.value='Emp';i.dispatchEvent(new Event('input',{bubbles:true}));",
        done: "!!document.querySelector('#topsearch-results .search-hit')" },
      { name: "ledger: search 'a' (new query)",
        action: "var i=document.querySelector('.topsearch-input');window.__s=document.getElementById('topsearch-results').innerHTML;i.value='ar';i.dispatchEvent(new Event('input',{bubbles:true}));",
        done: "document.getElementById('topsearch-results').innerHTML!==window.__s&&!!document.querySelector('#topsearch-results .search-hit')" },
      { name: "ledger: entity preview hover",
        action: "var l=document.querySelector('a.textlink[href*=\"country=\"],a.titlelink[href*=\"country=\"]');l.scrollIntoView();l.dispatchEvent(new MouseEvent('mouseover',{bubbles:true,clientX:5,clientY:5}));l.dispatchEvent(new MouseEvent('mouseenter',{bubbles:false}));l.focus();",
        done: "!!document.querySelector('.preview-card')&&document.querySelector('.preview-card').textContent.length>20",
        optional: "a.textlink[href*='country='],a.titlelink[href*='country=']" },
    ],
  });
  list.push({
    name: "galaxy", open: "/galaxy/{game}", openReady: PAGES.find((p) => p.group === "galaxy").ready, group: "interact",
    steps: [{
      name: "galaxy: move date slider",
      action: "var s=document.getElementById('galaxy-date-slider');window.__d=document.getElementById('galaxy-date-label').textContent;s.value=String(Math.round((Number(s.min)+Number(s.max))/2));s.dispatchEvent(new Event('input',{bubbles:true}));",
      done: "document.getElementById('galaxy-date-label').textContent!==window.__d",
    }],
  });
  return list;
}

// ------------------------------------------------------------------------- helpers
const median = (a) => { if (!a.length) return null; const s = [...a].sort((x, y) => x - y); const m = s.length >> 1; return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const fmt = (v, nd = 0) => (v === null || v === undefined ? "-" : Number(v).toFixed(nd));
const short = (g) => (g.length > 22 ? g.slice(0, 22) : g);

function parseArgs(argv) {
  const a = { outputDir: path.join(REPO, "output"), game: "", only: "", repeats: 3, label: "", out: null, interactions: true,
    timeout: 120, memLimitMb: 4096, compare: null, showBrowser: false };
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i];
    const v = () => argv[++i];
    if (k === "--output-dir") a.outputDir = path.resolve(v());
    else if (k === "--game") a.game = v();
    else if (k === "--only") a.only = v();
    else if (k === "--repeats") a.repeats = Number(v());
    else if (k === "--label") a.label = v();
    else if (k === "--out") a.out = path.resolve(v());
    else if (k === "--no-interactions") a.interactions = false;
    else if (k === "--timeout") a.timeout = Number(v());
    else if (k === "--mem-limit-mb") a.memLimitMb = Number(v());
    else if (k === "--show-browser") a.showBrowser = true;
    else if (k === "--compare") { a.compare = [v(), v()]; }
    else { console.error("unknown argument " + k); process.exit(2); }
  }
  return a;
}

function freePort() {
  return new Promise((resolve) => { const s = net.createServer(); s.listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => resolve(p)); }); });
}

class Server {
  constructor(args, workdir, port) { this.args = args; this.workdir = workdir; this.port = port; this.exited = null; this.log = ""; }
  async start() {
    fs.mkdirSync(path.join(this.workdir, "saves"), { recursive: true });
    const cfg = path.join(this.workdir, "config.yml");
    fs.writeFileSync(cfg, [
      `save_file_path: ${JSON.stringify(path.join(this.workdir, "saves"))}`,
      `base_output_path: ${JSON.stringify(this.args.outputDir)}`,
      "production: true", "host: 127.0.0.1", `port: ${this.port}`, "open_browser: false", "check_version: false",
      "log_level: WARNING", "log_to_file: false", "",
    ].join("\n"));
    // the web server only (no save monitor), like `python -m stellarisdashboard` minus cli.f_monitor_saves
    let cmd = ["uv", "run", "python", "-c", "from stellarisdashboard.dashboard_app import start_server; start_server()"];
    if (this.args.memLimitMb) cmd = ["prlimit", `--as=${this.args.memLimitMb * 1024 * 1024}`, ...cmd];
    this.proc = spawn(cmd[0], cmd.slice(1), { cwd: REPO, detached: true, stdio: ["ignore", "pipe", "pipe"],
      env: { ...process.env, STELLARIS_DASHBOARD_CONFIG: cfg, PYTHONHASHSEED: "0" } });
    const keep = (d) => { this.log = (this.log + d).slice(-4000); };
    this.proc.stdout.on("data", keep); this.proc.stderr.on("data", keep);
    this.proc.on("exit", (code, sig) => { this.exited = { code, sig }; });
    const deadline = Date.now() + 120000;
    while (Date.now() < deadline) {
      if (this.exited) throw new Error("server exited at startup: " + JSON.stringify(this.exited) + "\n" + this.log);
      try { const r = await fetch(`http://127.0.0.1:${this.port}/assets/theme.css`); if (r.ok) return; } catch (e) { /* not up yet */ }
      await sleep(200);
    }
    throw new Error("server did not start\n" + this.log);
  }
  /** RSS / peak RSS (MiB) of the server's python process: the biggest process of its process group. */
  mem() {
    let best = null;
    try {
      for (const pid of fs.readdirSync("/proc").filter((x) => /^\d+$/.test(x))) {
        try {
          const stat = fs.readFileSync(`/proc/${pid}/stat`, "utf8");
          const pgrp = Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[2]);
          if (pgrp !== this.proc.pid) continue;
          const st = fs.readFileSync(`/proc/${pid}/status`, "utf8");
          const g = (k) => { const m = st.match(new RegExp(k + ":\\s+(\\d+) kB")); return m ? Number(m[1]) / 1024 : null; };
          const cur = { rssMb: g("VmRSS"), hwmMb: g("VmHWM") };
          if (cur.rssMb !== null && (!best || cur.rssMb > best.rssMb)) best = cur;
        } catch (e) { /* process gone */ }
      }
    } catch (e) { /* no /proc */ }
    return best || { rssMb: null, hwmMb: null };
  }
  stop() { if (this.proc && !this.exited) { try { process.kill(-this.proc.pid, "SIGTERM"); } catch (e) { /* gone */ } } }
  get url() { return `http://127.0.0.1:${this.port}`; }
}

const INIT_SCRIPT = `
  window.__lt = 0; window.__ltN = 0;
  try { new PerformanceObserver(function (l) { l.getEntries().forEach(function (e) { window.__lt += e.duration; window.__ltN++; }); })
        .observe({ type: 'longtask', buffered: true }); } catch (e) {}
  window.__bench = { waitFor: function (src, timeout) {
    return new Promise(function (res, rej) {
      var t0 = performance.now();
      (function tick() {
        var ok = false; try { ok = (0, eval)(src); } catch (e) {}
        if (ok) return res(performance.now());
        if (performance.now() - t0 > timeout) return rej(new Error('predicate timeout: ' + src.slice(0, 80)));
        requestAnimationFrame(tick);
      })();
    });
  } };
`;

/** Per-page network tracker through CDP: bytes, requests, in-flight, last activity, errors. */
async function attachTracker(context, page, ignoreNet) {
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  await cdp.send("Performance.enable");
  const t = { bytes: 0, bodyBytes: 0, requests: 0, inflight: new Set(), lastEnd: Date.now(), failed: [], consoleErrors: [], urls: new Map() };
  cdp.on("Network.requestWillBeSent", (e) => {
    t.requests++;
    t.urls.set(e.requestId, e.request.url);
    if (!(ignoreNet && ignoreNet.test(e.request.url))) t.inflight.add(e.requestId);
  });
  cdp.on("Network.responseReceived", (e) => { if (e.response.status >= 400) t.failed.push(`${e.response.status} ${e.response.url}`); });
  cdp.on("Network.dataReceived", (e) => { t.bodyBytes += e.dataLength; });
  cdp.on("Network.loadingFinished", (e) => { t.bytes += e.encodedDataLength; t.inflight.delete(e.requestId); t.lastEnd = Date.now(); });
  cdp.on("Network.loadingFailed", (e) => {
    t.inflight.delete(e.requestId); t.lastEnd = Date.now();
    if (!e.canceled) t.failed.push(`FAILED ${t.urls.get(e.requestId)}: ${e.errorText}`);
  });
  page.on("pageerror", (e) => t.consoleErrors.push("pageerror: " + String(e.message).slice(0, 200)));
  page.on("console", (m) => { if (m.type() === "error") t.consoleErrors.push("console: " + m.text().slice(0, 200)); });
  t.cdp = cdp;
  t.idle = async (timeoutMs) => {
    const end = Date.now() + timeoutMs;
    while (Date.now() < end) {
      if (t.inflight.size === 0 && Date.now() - t.lastEnd >= IDLE_MS) return true;
      await sleep(25);
    }
    return false;
  };
  return t;
}

async function heapUsed(tracker) {
  const m = await tracker.cdp.send("Performance.getMetrics");
  const f = m.metrics.find((x) => x.name === "JSHeapUsedSize");
  return f ? f.value / 1048576 : null;
}

async function visit(browser, server, args, pageSpec, url) {
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 1 });
  await context.addInitScript(INIT_SCRIPT);
  const page = await context.newPage();
  const tracker = await attachTracker(context, page, pageSpec.ignoreNet);
  const res = { error: null };
  try {
    const timeout = args.timeout * 1000;
    const resp = await page.goto(server.url + url, { waitUntil: "commit", timeout });
    if (resp && resp.status() >= 400) res.error = `HTTP ${resp.status()}`;
    const tPred = await page.evaluate(([src, to]) => window.__bench.waitFor(src, to), [pageSpec.ready, timeout]);
    const origin = await page.evaluate(() => performance.timeOrigin);
    const idle = await tracker.idle(Math.max(timeout - tPred, 5000));
    if (!idle) res.error = (res.error ? res.error + "; " : "") + "network never idle";
    const nav = await page.evaluate(() => { const n = performance.getEntriesByType("navigation")[0]; return n ? { dcl: n.domContentLoadedEventEnd, load: n.loadEventEnd } : null; });
    res.dcl = nav ? nav.dcl : null;
    res.load = nav && nav.load > 0 ? nav.load : null;
    res.ready = Math.max(tPred, tracker.lastEnd - origin);
    res.bytes = tracker.bytes; res.bodyBytes = tracker.bodyBytes; res.requests = tracker.requests;
    res.longTaskMs = await page.evaluate(() => window.__lt);
    res.longTasks = await page.evaluate(() => window.__ltN);
    res.heapMb = await heapUsed(tracker);
    Object.assign(res, server.mem()); // server process memory after this page
    if (tracker.failed.length || tracker.consoleErrors.length) {
      res.error = [res.error, ...tracker.failed.slice(0, 3), ...tracker.consoleErrors.slice(0, 3)].filter(Boolean).join("; ");
    }
  } catch (e) {
    res.error = `${e.name}: ${String(e.message).split("\n")[0].slice(0, 200)}`;
  } finally {
    await context.close().catch(() => {});
  }
  return res;
}

async function runInteraction(browser, server, args, inter, game) {
  const out = [];
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 1 });
  await context.addInitScript(INIT_SCRIPT);
  const page = await context.newPage();
  const tracker = await attachTracker(context, page, null);
  const timeout = args.timeout * 1000;
  try {
    await page.goto(server.url + inter.open.replace("{game}", game), { waitUntil: "commit", timeout });
    await page.evaluate(([src, to]) => window.__bench.waitFor(src, to), [inter.openReady, timeout]);
    await tracker.idle(10000);
    for (const step of inter.steps) {
      const rec = { name: step.name, game, group: "interact", ms: null, bytes: null, requests: null, longTaskMs: null, error: null };
      try {
        if (step.optional && !(await page.evaluate((sel) => !!document.querySelector(sel), step.optional))) throw new Error("element not on the page: " + step.optional);
        const b0 = tracker.bytes, r0 = tracker.requests;
        const lt0 = await page.evaluate(() => window.__lt);
        const ms = await page.evaluate(async ([action, done, to]) => {
          const t0 = performance.now();
          (0, eval)(action);
          const t1 = await window.__bench.waitFor(done, to);
          return t1 - t0;
        }, [step.action, step.done, timeout]);
        await tracker.idle(10000);
        rec.ms = ms; rec.bytes = tracker.bytes - b0; rec.requests = tracker.requests - r0;
        rec.longTaskMs = (await page.evaluate(() => window.__lt)) - lt0;
      } catch (e) {
        rec.error = `${e.name}: ${String(e.message).split("\n")[0].slice(0, 160)}`;
      }
      out.push(rec);
    }
    if (tracker.failed.length) out.push({ name: inter.name + " (network errors)", game, group: "interact", ms: null, error: tracker.failed.slice(0, 3).join("; ") });
  } catch (e) {
    out.push({ name: inter.name + " (open)", game, group: "interact", ms: null, error: `${e.name}: ${String(e.message).split("\n")[0].slice(0, 160)}` });
  } finally {
    await context.close().catch(() => {});
  }
  return out;
}

// ------------------------------------------------------------------------- main
function listGames(dir, prefix) {
  const d = path.join(dir, "db");
  return fs.existsSync(d) ? fs.readdirSync(d).filter((f) => f.endsWith(".db") && f.startsWith(prefix)).map((f) => f.slice(0, -3)).sort() : [];
}

function graphTabs() {
  // the tab layout of the default config (read through the app itself, with the generated config)
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "fb_tabs_"));
  const cfg = path.join(tmp, "config.yml");
  fs.writeFileSync(cfg, "log_level: WARNING\nlog_to_file: false\n");
  const out = execFileSync("uv", ["run", "python", "-c",
    "import json;from stellarisdashboard import config;print('TABS'+json.dumps(list(config.CONFIG.tab_layout)+([] if config.MARKET_TAB in config.CONFIG.tab_layout else [config.MARKET_TAB])))"],
    { cwd: REPO, env: { ...process.env, STELLARIS_DASHBOARD_CONFIG: cfg }, encoding: "utf8" });
  return JSON.parse(out.split("\n").find((l) => l.startsWith("TABS")).slice(4));
}

function table(rows) {
  const lines = ["| page | game | visit | DCL ms | load ms | ready ms | KiB | requests | long-task ms | browser heap MiB | server RSS MiB | server peak MiB |", "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"];
  for (const r of rows) {
    const err = r.error ? " **ERR**" : "";
    lines.push(`| ${r.name}${err} | ${short(r.game)} | ${r.visit} | ${fmt(r.dcl)} | ${fmt(r.load)} | ${fmt(r.ready)} | ${fmt(r.bytes / 1024, 0)} | ${fmt(r.requests)} | ${fmt(r.longTaskMs)} | ${fmt(r.heapMb, 1)} | ${fmt(r.rssMb)} | ${fmt(r.hwmMb)} |`);
  }
  return lines.join("\n");
}

function compare(aPath, bPath, only) {
  const a = JSON.parse(fs.readFileSync(aPath, "utf8")), b = JSON.parse(fs.readFileSync(bPath, "utf8"));
  const key = (r) => `${r.name}|${r.game}|${r.visit}`;
  const ia = new Map(a.pages.map((r) => [key(r), r]));
  const ratio = (x, y) => (x && y ? (x / y).toFixed(2) : "-");
  const lines = [`Comparing A=${a.label} with B=${b.label}; x = A / B (>1: B is faster/smaller)`, "",
    "| page | game | visit | ready A | ready B | ready x | load x | KiB A | KiB B | req A | req B | long-task A | long-task B |", "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"];
  let sa = 0, sb = 0;
  for (const rb of b.pages) {
    if (only && !rb.name.includes(only)) continue;
    const ra = ia.get(key(rb)); if (!ra) continue;
    lines.push(`| ${rb.name} | ${short(rb.game)} | ${rb.visit} | ${fmt(ra.ready)} | ${fmt(rb.ready)} | ${ratio(ra.ready, rb.ready)} | ${ratio(ra.load, rb.load)} | ${fmt(ra.bytes / 1024)} | ${fmt(rb.bytes / 1024)} | ${fmt(ra.requests)} | ${fmt(rb.requests)} | ${fmt(ra.longTaskMs)} | ${fmt(rb.longTaskMs)} |`);
    if (rb.visit === "warm") { sa += ra.ready || 0; sb += rb.ready || 0; }
  }
  lines.push("", `TOTAL warm ready: ${sa.toFixed(0)} -> ${sb.toFixed(0)} ms (x${ratio(sa, sb)})`);
  lines.push("", "| server memory MiB | game | idle A | idle B | peak A | peak B | retained A | retained B |", "|---|---|---:|---:|---:|---:|---:|---:|");
  for (const [g, y] of Object.entries(b.mem || {})) {
    const x = (a.mem || {})[g] || {};
    lines.push(`| waitress process | ${short(g)} | ${fmt(x.idleMb)} | ${fmt(y.idleMb)} | ${fmt(x.peakMb)} | ${fmt(y.peakMb)} | ${fmt(x.endMb)} | ${fmt(y.endMb)} |`);
  }
  lines.push("", "| page | game | visit | browser heap A | browser heap B | server RSS A | server RSS B |", "|---|---|---|---:|---:|---:|---:|");
  for (const rb of b.pages) {
    if (only && !rb.name.includes(only)) continue;
    const ra = ia.get(key(rb)); if (!ra || rb.visit !== "warm") continue;
    lines.push(`| ${rb.name} | ${short(rb.game)} | ${rb.visit} | ${fmt(ra.heapMb, 1)} | ${fmt(rb.heapMb, 1)} | ${fmt(ra.rssMb)} | ${fmt(rb.rssMb)} |`);
  }
  const ib = new Map(a.interactions.map((r) => [`${r.name}|${r.game}`, r]));
  lines.push("", "| interaction | game | A ms | B ms | x |", "|---|---|---:|---:|---:|");
  for (const rb of b.interactions) {
    if (only && !rb.name.includes(only)) continue;
    const ra = ib.get(`${rb.name}|${rb.game}`); if (!ra) continue;
    lines.push(`| ${rb.name} | ${short(rb.game)} | ${fmt(ra.ms)} | ${fmt(rb.ms)} | ${ratio(ra.ms, rb.ms)} |`);
  }
  console.log(lines.join("\n"));
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.compare) return compare(args.compare[0], args.compare[1], args.only);
  const { chromium } = require("playwright");
  const games = listGames(args.outputDir, args.game);
  if (!games.length) { console.error(`no databases in ${path.join(args.outputDir, "db")}`); process.exit(1); }
  const tabs = graphTabs();
  const pagesOut = [], inter = [], mems = {};
  const browser = await chromium.launch({ headless: !args.showBrowser, args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "frontend_bench_"));
  const servers = [];
  const cleanup = () => servers.forEach((s) => s.stop());
  process.on("SIGINT", () => { cleanup(); process.exit(130); });
  try {
    for (const game of games) {
      console.error(`# ${game}: starting server`);
      const server = new Server(args, path.join(tmp, game), await freePort());
      servers.push(server);
      await server.start();
      mems[game] = { idleMb: server.mem().rssMb };
      const specs = [];
      for (const p of PAGES) {
        if (p.per === "tab") for (const t of tabs) specs.push([p, p.name.replace("{tab}", t), p.path.replace("{game}", game).replace("{tab}", encodeURIComponent(t))]);
        else specs.push([p, p.name, p.path.replace("{game}", game)]);
      }
      for (const [spec, name, url] of specs) {
        if (args.only && !name.includes(args.only)) continue;
        if (spec.per === "none" && game !== games[0]) continue; // game independent: measure once
        const visits = ["server-cold", ...Array(args.repeats).fill("warm")];
        const warm = [];
        for (const v of visits) {
          if (server.exited) { pagesOut.push({ name, game, group: spec.group, visit: v, error: `server died: ${JSON.stringify(server.exited)} ${server.log.split("\n").slice(-2).join(" ")}` }); break; }
          const r = await visit(browser, server, args, spec, url);
          Object.assign(r, { name, game: spec.per === "none" ? "(shared)" : game, group: spec.group, visit: v });
          if (v === "warm") warm.push(r); else pagesOut.push(r);
          console.error(`  ${name} [${v}] ready=${fmt(r.ready)} ms ${r.error ? "ERROR " + r.error : ""}`);
        }
        if (warm.length) {
          const num = (k) => median(warm.map((r) => r[k]).filter((x) => x !== null && x !== undefined));
          const errs = [...new Set(warm.map((r) => r.error).filter(Boolean))];
          pagesOut.push({ name, game: warm[0].game, group: spec.group, visit: "warm", dcl: num("dcl"), load: num("load"), ready: num("ready"),
            bytes: num("bytes"), bodyBytes: num("bodyBytes"), requests: num("requests"), longTaskMs: num("longTaskMs"), longTasks: num("longTasks"),
            heapMb: num("heapMb"), rssMb: warm[warm.length - 1].rssMb, hwmMb: warm[warm.length - 1].hwmMb, readySamples: warm.map((r) => r.ready), error: errs.join(" | ") || null });
        }
      }
      if (args.interactions) {
        for (const spec of interactions(tabs)) {
          if (args.only && !spec.name.includes(args.only) && !spec.steps.some((s) => s.name.includes(args.only))) continue;
          const samples = [];
          for (let i = 0; i < args.repeats; i++) {
            if (server.exited) break;
            const r = await runInteraction(browser, server, args, { ...spec, steps: spec.steps.filter((s) => !args.only || s.name.includes(args.only) || spec.name.includes(args.only)) }, game);
            samples.push(r);
          }
          const names = (samples[0] || []).map((r) => r.name);
          for (const n of names) {
            const rs = samples.map((s) => s.find((r) => r.name === n)).filter(Boolean);
            const ok = rs.filter((r) => r.ms !== null && !r.error);
            const m = (k) => median(ok.map((r) => r[k]).filter((x) => x !== null && x !== undefined));
            inter.push({ name: n, game, group: "interact", ms: m("ms"), bytes: m("bytes"), requests: m("requests"), longTaskMs: m("longTaskMs"),
              samples: ok.map((r) => r.ms), error: ok.length === rs.length ? null : [...new Set(rs.map((r) => r.error).filter(Boolean))].join(" | ") });
            console.error(`  interaction ${n}: ${fmt(m("ms"), 1)} ms`);
          }
        }
      }
      Object.assign(mems[game], { endMb: server.mem().rssMb, peakMb: server.mem().hwmMb });
      server.stop();
      await sleep(500);
    }
  } finally {
    cleanup();
    await browser.close().catch(() => {});
  }
  const result = { label: args.label, timestamp: new Date().toISOString(), outputDir: args.outputDir, repeats: args.repeats, tabs, mem: mems, pages: pagesOut, interactions: inter };
  if (args.out) { fs.mkdirSync(path.dirname(args.out), { recursive: true }); fs.writeFileSync(args.out, JSON.stringify(result, null, 1)); }
  console.log(`## frontend_bench ${args.label} (repeats=${args.repeats}, output-dir=${args.outputDir}, median of warm visits)\n`);
  console.log("Server process memory (MiB RSS of the waitress python process, fresh process per game):\n");
  console.log("| game | idle after startup | peak (VmHWM) | retained after all pages + interactions |\n|---|---:|---:|---:|");
  for (const [g, m] of Object.entries(mems)) console.log(`| ${short(g)} | ${fmt(m.idleMb)} | ${fmt(m.peakMb)} | ${fmt(m.endMb)} |`);
  console.log("");
  console.log(table(pagesOut));
  console.log("\n### Interactions (median ms from action to rendered)\n");
  console.log("| interaction | game | ms | KiB | requests | long-task ms |\n|---|---|---:|---:|---:|---:|");
  for (const r of inter) console.log(`| ${r.name}${r.error ? " **ERR**" : ""} | ${short(r.game)} | ${fmt(r.ms, 1)} | ${fmt((r.bytes || 0) / 1024)} | ${fmt(r.requests)} | ${fmt(r.longTaskMs)} |`);
  const errs = [...pagesOut, ...inter].filter((r) => r.error);
  console.log(`\n### Errors (${errs.length})\n`);
  for (const r of errs) console.log(`- ${r.name} [${short(r.game)}${r.visit ? " " + r.visit : ""}]: ${r.error}`);
  if (!errs.length) console.log("none");
}

main().catch((e) => { console.error(e); process.exit(1); });
