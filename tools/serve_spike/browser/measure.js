// usage: node measure.js <kind: dash|spike|load> <reps> <url>...
// Prints one JSON line per URL load: time to all graphs drawn, bytes, long-task time, JS heap.
const puppeteer = require('puppeteer-core');

const READY = {
  // Dash graphs page: every card in the grid has a drawn plotly figure
  dash: `(() => { const g = document.querySelector('.tl-grid'); if (!g) return false;
     const cards = g.children.length; if (!cards) return false;
     return document.querySelectorAll('.tl-grid .js-plotly-plot .main-svg').length >= cards; })()`,
  spike: `window.__done !== undefined`,
  load: `document.readyState === 'complete'`,
};

(async () => {
  const [kind, reps, ...urls] = process.argv.slice(2);
  const browser = await puppeteer.launch({
    executablePath: '/usr/bin/google-chrome', headless: true,
    args: ['--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage', '--window-size=1600,1000'],
  });
  const shared = process.env.SHARED_CTX ? await browser.createBrowserContext() : null;
  for (const url of urls) {
    for (let i = 0; i < Number(reps); i++) {
      const ctx = shared || await browser.createBrowserContext();
      const page = await ctx.newPage();
      await page.setViewport({width: 1600, height: 1000});
      await page.evaluateOnNewDocument(() => {
        window.__longTasks = 0;
        try {
          new PerformanceObserver(l => { for (const e of l.getEntries()) window.__longTasks += e.duration; })
            .observe({type: 'longtask', buffered: true});
        } catch (e) {}
      });
      const t0 = Date.now();
      await page.goto(url, {waitUntil: 'domcontentloaded', timeout: 300000});
      await page.waitForFunction(READY[kind], {timeout: 300000, polling: 50});
      const wall = Date.now() - t0;
      await new Promise(r => setTimeout(r, 300));
      const m = await page.evaluate(() => {
        const res = performance.getEntriesByType('resource');
        const nav = performance.getEntriesByType('navigation')[0];
        let bytes = nav ? nav.decodedBodySize : 0, xfer = 0, api = 0;
        for (const r of res) { bytes += r.decodedBodySize; if (/_dash-update-component|\/api\//.test(r.name)) api += r.decodedBodySize; }
        return {bytes, api_bytes: api, long_tasks_ms: Math.round(window.__longTasks),
                js_heap_mb: performance.memory ? +(performance.memory.usedJSHeapSize / 1e6).toFixed(1) : null,
                fetched_ms: window.__fetched ? Math.round(window.__fetched) : null, inpage_ms: window.__render ? Math.round(window.__render) : null, script_start_ms: window.__start ? Math.round(window.__start) : null,
                plots: document.querySelectorAll('.js-plotly-plot').length,
                svg_nodes: document.querySelectorAll('svg *').length};
      });
      const pm = await page.metrics();
      console.log(JSON.stringify({url, rep: i, ready_ms: wall, ...m, dom_nodes: pm.Nodes,
                                  js_heap_total_mb: +(pm.JSHeapTotalSize / 1e6).toFixed(1)}));
      if (shared) await page.close(); else await ctx.close();
    }
  }
  await browser.close();
})().catch(e => { console.error(e); process.exit(1); });
