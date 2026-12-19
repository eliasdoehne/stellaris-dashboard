# Vendored front-end libraries

These are pinned, pre-built bundles served directly by Flask (`/static/vendor/...`)
so the dashboard works offline. There is no build step — to upgrade, drop in a new
pinned file and update the version note below.

## deck.gl.min.js

- **Library:** [deck.gl](https://deck.gl/) (vis.gl / OpenJS Foundation) — WebGL2 visualization framework.
- **Version:** 9.1.12
- **Source:** https://unpkg.com/deck.gl@9.1.12/dist.min.js
- **Global:** exposes `window.deck` (UMD bundle: core + layers + extensions).
- **Used by:** the Galaxy Map page (`templates/galaxy_map.html` + `assets/galaxy_map.js`).

The standalone `dist.min.js` bundles `@deck.gl/core`, `@deck.gl/layers`,
`@deck.gl/aggregation-layers` and `@deck.gl/extensions` — enough for the
`OrthographicView`, `SolidPolygonLayer`, `PathLayer`, `ScatterplotLayer`,
`TextLayer`, and `CollisionFilterExtension` used by the galaxy map. It has no
dependency on React, Mapbox, or MapLibre.

- **License:** MIT (the minified bundle has no banner, so the license text is
  kept alongside it in `deck.gl.LICENSE`). Bundled transitive deps are MIT /
  Apache-2.0 / BSD-style; their notices remain inside the minified source.

## uPlot.iife.min.js / uPlot.min.css

- **Library:** [uPlot](https://github.com/leeoniya/uPlot) (Leon Sorokin) — small, fast canvas charts.
- **Version:** 1.6.32
- **Source:** https://registry.npmjs.org/uplot/-/uplot-1.6.32.tgz (`dist/uPlot.iife.min.js`, `dist/uPlot.min.css`).
  The tarball was checked against the registry (`dist.shasum` c800a63b432bad692d6d746f44f0882aa73a49ae,
  `dist.integrity` sha512-KIMVnG68zvu5XXUbC4LQEPnhwOxBuLyW1AHtpm6IKTXImkbLgkMy+jabjLgSLMasNuGGzQm/ep3tOkyTxpiQIw==).
- **Global:** exposes `window.uPlot`.
- **Used by:** the Graphs page (`templates/timeline_page.html` + `assets/graphs.js`).
- **License:** MIT, in `uPlot.LICENSE`.
