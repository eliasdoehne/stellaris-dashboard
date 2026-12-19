# Vendored front-end libraries

These are pinned, pre-built bundles served directly by Flask (`/assets/vendor/...`)
so the dashboard works offline. There is no build step — to upgrade, drop in a new
pinned file and update the version note below.

## uPlot.iife.min.js / uPlot.min.css

- **Library:** [uPlot](https://github.com/leeoniya/uPlot) (Leon Sorokin) — small, fast canvas charts.
- **Version:** 1.6.32
- **Source:** https://registry.npmjs.org/uplot/-/uplot-1.6.32.tgz (`dist/uPlot.iife.min.js`, `dist/uPlot.min.css`).
  The tarball was checked against the registry (`dist.shasum` c800a63b432bad692d6d746f44f0882aa73a49ae,
  `dist.integrity` sha512-KIMVnG68zvu5XXUbC4LQEPnhwOxBuLyW1AHtpm6IKTXImkbLgkMy+jabjLgSLMasNuGGzQm/ep3tOkyTxpiQIw==).
- **Global:** exposes `window.uPlot`.
- **Used by:** the Graphs page (`templates/timeline_page.html` + `assets/graphs.js`).
- **License:** MIT, in `uPlot.LICENSE`.
