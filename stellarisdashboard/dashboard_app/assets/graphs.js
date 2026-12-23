// The graphs page (/timeline/): loads the plots of a tab from /api/graphs/ and draws them with uPlot.
//
// The data of a plot is {id, title, style, x_label, y_label, y_reversed, x: [days], traces: [{key, name,
// color, y: [...]}]} (see graph_data.py). Everything that comes from the game (names) is put into the page
// as text, never as HTML.
(function () {
    "use strict";

    var metaElement = document.getElementById("graphs-meta");
    if (!metaElement || !window.uPlot) return;
    var meta = JSON.parse(metaElement.textContent);
    var T = meta.i18n;
    var logic = window.dashboardLogic; // logic.js
    var NET_TRACE = logic.NET_TRACE;

    var TEXT_COLOR = "rgba(217,217,217,1)"; // --text
    var TEXT_DIM = "rgba(151,163,156,1)"; // --text-dim
    var GRID_COLOR = "rgba(58,79,71,0.6)"; // --line
    var AREA_BORDER_COLOR = "rgba(0,0,0,0.65)"; // between stacked areas
    var FONT = "12px system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif";
    var SUBDUED_ALPHA = 0.28; // the other countries, in a plot in which the player stands out
    var PLAYER_WIDTH = 2.6;
    var TOOLTIP_MAX_ROWS = 30;
    var NORMALIZE_KEY = "sd.graphs.normalize";

    var grid = document.getElementById("graph-grid");
    var message = document.getElementById("graph-message");
    var perspectiveSelect = document.getElementById("graphs-perspective");
    var normalizeBox = document.getElementById("graphs-normalize");
    var titleElement = document.getElementById("graph-tab-title");

    var state = {
        tab: meta.tab,
        perspective: meta.perspective,
        normalize: false,
        cards: [], // {plot, playerKey, element, body, observer} and what showChart adds
        loads: 0, // identifies the latest load, to ignore answers that come late
        views: new Map(), // URL -> {etag, payload}: what the tabs seen on this page showed
        modal: null,
    };

    try {
        state.normalize = localStorage.getItem(NORMALIZE_KEY) === "1";
    } catch (e) { /* no storage: start unchecked */ }

    // ------------------------------------------------------------------ helpers

    function hexToRgba(hex, alpha) {
        var n = parseInt(hex.slice(1), 16);
        return "rgba(" + (n >> 16) + "," + ((n >> 8) & 255) + "," + (n & 255) + "," + alpha + ")";
    }

    function format(template, values) {
        // function replacers: the texts may contain "$" patterns
        return template
            .replace("{date}", function () { return values.date; })
            .replace("{value}", function () { return values.value; })
            .replace("{label}", function () { return values.label; });
    }

    function hoverText(day, value, name) {
        return format(T.hover, {date: logic.daysToDate(day), value: value.toFixed(2), label: name});
    }

    function element(tag, className, text) {
        var el = document.createElement(tag);
        if (className) el.className = className;
        if (text !== undefined) el.textContent = text;
        return el;
    }

    function years(plot) {
        return plot.x.map(function (day) { return logic.START_YEAR + day / logic.DAYS_PER_YEAR; });
    }

    // ------------------------------------------------------------ chart options

    function yScale(plot, normalize) {
        var scale = {};
        if (plot.y_reversed) scale.dir = -1; // rankings: the best is at the top
        if (plot.style === "stacked") {
            scale.range = normalize
                ? function () { return [0, 100]; }
                : function (u, min, max) { return [0, max > 0 ? max * 1.04 : 1]; };
        } else if (plot.style === "budget") {
            scale.range = function (u, min, max) {
                var low = Math.min(min, 0), high = Math.max(max, 0);
                var margin = (high - low) * 0.04 || 1;
                return [low < 0 ? low - margin : 0, high > 0 ? high + margin : 0];
            };
        }
        return scale; // else uPlot's automatic range
    }

    // The data and the options of a chart. `view` is what the tooltip reads: the plot and, per series, its layer.
    function chartSetup(plot, options) {
        var hidden = options.hidden || new Set();
        var built = logic.buildLayers(plot, hidden, options.normalize);
        var layers = built.layers;
        var player = options.compact && plot.style === "line" && options.playerKey != null
            ? layers.findIndex(function (layer) { return plot.traces[layer.trace].key === options.playerKey; })
            : -1;
        if (player > 0) {
            // draw the player's line last, on top of the others
            layers = layers.slice(0, player).concat(layers.slice(player + 1), [layers[player]]);
            player = layers.length - 1;
        }
        var x = years(plot);
        var data = [x];
        var series = [{}];
        var bands = [];
        var lastOfGroup = {pos: -1, neg: -1};
        var filled = plot.style !== "line";
        var infos = []; // for the tooltip: the layer behind each series
        layers.forEach(function (layer, position) {
            var trace = plot.traces[layer.trace];
            var emphasized = player >= 0;
            var isPlayer = emphasized && position === player;
            var entry = {
                label: trace.name,
                points: {show: false},
                spanGaps: false,
                stroke: trace.color,
                width: options.compact ? 1.5 : 2,
            };
            if (filled) {
                entry.stroke = AREA_BORDER_COLOR;
                entry.width = 1;
                var fill = hexToRgba(trace.color, 0.5);
                var below = lastOfGroup[layer.group];
                if (below < 0) {
                    entry.fill = fill;
                    entry.fillTo = function () { return 0; };
                } else {
                    bands.push({series: [position + 1, below], fill: fill, dir: layer.group === "neg" ? 1 : -1});
                }
                lastOfGroup[layer.group] = position + 1;
            } else if (emphasized) {
                entry.width = isPlayer ? PLAYER_WIDTH : 1;
                entry.stroke = hexToRgba(trace.color, isPlayer ? 1 : SUBDUED_ALPHA);
            }
            series.push(entry);
            data.push(layer.values);
            infos.push(layer);
        });
        if (built.net) {
            series.push({label: T.net_result, stroke: "#ffffff", width: 2, points: {show: false}});
            data.push(built.net);
            infos.push({trace: NET_TRACE, group: null, values: built.net});
        }
        var uOptions = {
            width: options.width,
            height: options.height,
            series: series,
            bands: bands,
            legend: {show: false},
            focus: {alpha: 0.3},
            padding: options.compact ? [10, 22, 0, 0] : [16, 24, 0, 0],
            cursor: {points: {show: false}, drag: {x: true, y: false, setScale: true}},
            scales: {
                x: {
                    time: false,
                    range: function (u, min, max) { return min === max ? [min - 0.5, max + 0.5] : [min, max]; },
                },
                y: yScale(plot, options.normalize),
            },
            axes: [
                {
                    stroke: TEXT_COLOR,
                    font: FONT,
                    grid: {show: false},
                    ticks: {show: false},
                    incrs: [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000],
                    space: 80,
                    values: function (u, values) {
                        // no label for a tick at the very edge, it would be cut off
                        var sc = u.scales.x, edge = (sc.max - sc.min) * 0.04;
                        return values.map(function (v) { return sc.max - v < edge ? "" : String(Math.round(v)); });
                    },
                    label: options.compact ? undefined : plot.x_label || undefined,
                    labelFont: FONT,
                },
                {
                    stroke: TEXT_COLOR,
                    font: FONT,
                    grid: {stroke: GRID_COLOR, width: 1},
                    ticks: {show: false},
                    label: options.compact ? undefined : plot.y_label || undefined,
                    labelFont: FONT,
                },
            ],
        };
        var view = {plot: plot, infos: infos};
        uOptions.plugins = [tooltipPlugin(view)];
        return {data: data, options: uOptions, view: view, layout: logic.chartLayout(plot, infos, options.normalize)};
    }

    // Shows the plot of a card or of the modal in its chart: in place if only the values differ from those it
    // shows, else in a new chart. Both keep the zoom and the position of the pointer.
    function showChart(holder, container, options) {
        var setup = chartSetup(holder.plot, options);
        var chart = holder.chart;
        var zoom = null, pointer = null;
        if (chart) {
            zoom = logic.zoomedRange(chart.scales.x.min, chart.scales.x.max, chart.data[0]);
            if (chart.cursor.left >= 0) pointer = {left: chart.cursor.left, top: chart.cursor.top};
        }
        if (chart && holder.layout === setup.layout) {
            Object.assign(holder.view, setup.view);
            chart.setData(setup.data, !zoom);
            if (zoom) chart.redraw();
        } else {
            if (chart) chart.destroy();
            chart = holder.chart = new uPlot(setup.options, setup.data, container);
            holder.view = setup.view;
            holder.layout = setup.layout;
            if (zoom) chart.setScale("x", zoom);
        }
        if (pointer) chart.setCursor(pointer);
    }

    // ------------------------------------------------------------------- tooltip

    function tooltipPlugin(view) {
        var tip = element("div", "tl-tooltip");
        tip.hidden = true;
        var focused = 0;

        function place(u) {
            var wrap = u.over.parentNode;
            var left = u.over.offsetLeft + u.cursor.left + 14;
            var top = u.over.offsetTop + u.cursor.top + 14;
            if (left + tip.offsetWidth > wrap.clientWidth) left = Math.max(0, left - tip.offsetWidth - 28);
            if (top + tip.offsetHeight > wrap.clientHeight) top = Math.max(0, top - tip.offsetHeight - 28);
            tip.style.left = left + "px";
            tip.style.top = top + "px";
        }

        function row(parent, color, text, className) {
            var line = element("div", "tl-tooltip__row" + (className ? " " + className : ""));
            if (color) {
                var swatch = element("span", "tl-tooltip__swatch");
                swatch.style.background = color;
                line.appendChild(swatch);
            }
            line.appendChild(element("span", null, text));
            parent.appendChild(line);
        }

        // line plots: the trace nearest to the cursor
        function nearest(u, idx) {
            var best = 0, bestDistance = 30; // pixels
            for (var s = 1; s < u.series.length; s++) {
                if (!u.series[s].show) continue;
                var value = u.data[s][idx];
                if (value == null || value === 0) continue;
                var distance = Math.abs(u.valToPos(value, "y") - u.cursor.top);
                if (distance < bestDistance) {
                    best = s;
                    bestDistance = distance;
                }
            }
            return best;
        }

        function update(u) {
            var idx = u.cursor.idx;
            if (idx == null || u.cursor.left < 0) {
                tip.hidden = true;
                focus(u, 0);
                return;
            }
            var plot = view.plot, infos = view.infos;
            var day = plot.x[idx];
            tip.textContent = "";
            if (plot.style === "line") {
                var s = nearest(u, idx);
                focus(u, s);
                if (!s) { tip.hidden = true; return; }
                var trace = plot.traces[infos[s - 1].trace];
                row(tip, trace.color, hoverText(day, trace.y[idx], trace.name));
            } else {
                var rows = [];
                infos.forEach(function (info) {
                    if (info.trace === NET_TRACE) {
                        var net = info.values[idx];
                        if (net) rows.push({color: "#ffffff", name: T.net_result, value: net});
                        return;
                    }
                    if (rows.some(function (r) { return r.trace === info.trace; })) return; // the other part of an item
                    var item = plot.traces[info.trace];
                    var value = item.y[idx];
                    if (value) rows.push({color: item.color, name: item.name, value: value, trace: info.trace});
                });
                if (!rows.length) { tip.hidden = true; return; }
                if (rows.length > TOOLTIP_MAX_ROWS) {
                    var limit = rows.map(function (r) { return Math.abs(r.value); }).sort(function (a, b) { return b - a; })[TOOLTIP_MAX_ROWS - 1];
                    rows = rows.filter(function (r) { return Math.abs(r.value) >= limit; }).slice(0, TOOLTIP_MAX_ROWS);
                }
                rows.forEach(function (r) { row(tip, r.color, hoverText(day, r.value, r.name)); });
            }
            tip.hidden = false;
            place(u);
        }

        function focus(u, s) {
            if (view.plot.style !== "line" || s === focused) return;
            focused = s;
            u.setSeries(s || null, {focus: true}, false);
        }

        return {
            hooks: {
                init: function (u) { u.over.parentNode.appendChild(tip); },
                setCursor: update,
            },
        };
    }

    // ------------------------------------------------------------------ the cards

    function removeCard(card) {
        card.observer.disconnect();
        card.chart.destroy();
        card.element.remove();
    }

    function clearCards() {
        state.cards.forEach(removeCard);
        state.cards = [];
        grid.textContent = "";
        grid.removeAttribute("data-graphs-ready");
    }

    function setMessage(text) {
        message.hidden = !text;
        message.textContent = text || "";
    }

    function showSkeleton(tab) {
        clearCards();
        setMessage("");
        (meta.tabs[tab] || []).forEach(function (plot) {
            var card = element("div", "tl-card tl-plot-card");
            var header = element("div", "tl-plot-card__header");
            header.appendChild(element("span", "tl-plot-card__title", plot.title));
            card.appendChild(header);
            card.appendChild(element("div", "tl-skeleton"));
            grid.appendChild(card);
        });
    }

    function chartWidth(el) {
        return Math.max(120, Math.floor(el.clientWidth));
    }

    function drawCard(card) {
        showChart(card, card.body, {
            compact: true,
            normalize: state.normalize,
            playerKey: card.playerKey,
            width: chartWidth(card.body),
            height: meta.compact_height,
        });
    }

    function makeCard(plot) {
        var card = {plot: plot, chart: null, observer: null};
        var el = card.element = element("div", "tl-card tl-plot-card");
        var header = element("div", "tl-plot-card__header");
        header.title = T.enlarge;
        header.tabIndex = 0;
        header.setAttribute("role", "button");
        header.appendChild(element("span", "tl-plot-card__title", plot.title));
        header.appendChild(element("span", "tl-expand-icon", "⤢"));
        header.addEventListener("click", function () { openModal(card.plot); });
        header.addEventListener("keydown", function (e) {
            if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                openModal(card.plot);
            }
        });
        card.body = element("div", "tl-graph tl-graph--compact");
        card.body.style.height = meta.compact_height + "px";
        el.appendChild(header);
        el.appendChild(card.body);
        return card;
    }

    // Shows the plots of a tab. The cards of plots that are on the page already are updated in place.
    function showPlots(payload) {
        if (!payload.plots.length) {
            clearCards();
            setMessage(T.no_data);
            return;
        }
        setMessage("");
        if (!state.cards.length) grid.textContent = ""; // the skeleton
        var old = new Map(state.cards.map(function (card) { return [card.plot.id, card]; }));
        state.cards = payload.plots.map(function (plot) {
            var card = old.get(plot.id) || makeCard(plot);
            old.delete(plot.id);
            card.plot = plot;
            card.playerKey = payload.player_key;
            return card;
        });
        old.forEach(removeCard);
        state.cards.forEach(function (card, position) {
            if (grid.children[position] !== card.element) grid.insertBefore(card.element, grid.children[position] || null);
        });
        // all cards are in the page before the first chart is drawn, so that the layout is settled
        state.cards.forEach(function (card) {
            drawCard(card);
            if (card.observer) return;
            var lastWidth = chartWidth(card.body);
            card.observer = new ResizeObserver(function () {
                var width = chartWidth(card.body);
                if (width !== lastWidth && card.chart) {
                    lastWidth = width;
                    card.chart.setSize({width: width, height: meta.compact_height});
                }
            });
            card.observer.observe(card.body);
        });
        grid.setAttribute("data-graphs-ready", "1"); // all charts are drawn (read by tools/perf/frontend_bench.mjs)
    }

    // ------------------------------------------------------------------ loading

    function apiUrl(tab, perspective) {
        var url = meta.api + encodeURIComponent(tab);
        return perspective != null ? url + "?perspective=" + encodeURIComponent(perspective) : url;
    }

    // Draws what this page showed before at once and asks the server whether it is still current.
    function load() {
        var known = state.views.get(apiUrl(state.tab, state.perspective));
        if (known) {
            clearCards();
            showPlots(known.payload);
        } else {
            showSkeleton(state.tab);
        }
        revalidate();
    }

    // Asks the server for the plots on the page and shows them if they are new.
    function revalidate() {
        var token = ++state.loads;
        var url = apiUrl(state.tab, state.perspective);
        var known = state.views.get(url);
        fetch(url, {cache: "no-cache", headers: {Accept: "application/json"}})
            .then(function (response) {
                if (!response.ok) throw new Error("HTTP " + response.status);
                var etag = response.headers.get("ETag");
                if (known && etag && etag === known.etag) return null;
                return response.json().then(function (payload) { return {etag: etag, payload: payload}; });
            })
            .then(function (view) {
                if (!view || token !== state.loads) return;
                state.views.set(url, view);
                updatePerspectives(view.payload.perspectives);
                showPlots(view.payload);
                updateModal(view.payload);
            })
            .catch(function (error) {
                if (token !== state.loads) return;
                console.error("Loading the graphs failed", error);
                if (!known) {
                    clearCards();
                    setMessage(T.load_failed);
                }
            });
    }

    // ---------------------------------------------------------------------- modal

    var modal = document.getElementById("plot-modal");
    var modalChart = document.getElementById("modal-chart");
    var modalLegend = document.getElementById("modal-legend");
    var legendFilter = document.getElementById("modal-legend-filter");
    legendFilter.placeholder = T.filter_legend;

    function modalHeight() {
        return Math.max(300, Math.min(meta.plot_height, window.innerHeight - 260));
    }

    function drawModalChart() {
        var m = state.modal;
        var isLine = m.plot.style === "line";
        showChart(m, modalChart, {
            compact: false,
            normalize: state.normalize,
            hidden: isLine ? null : m.hidden, // the chart of a line plot has all lines, see applyHidden
            width: chartWidth(modalChart),
            height: modalHeight(),
        });
        if (isLine) {
            m.chart.batch(function () {
                m.plot.traces.forEach(function (t, index) {
                    var show = !m.hidden.has(index);
                    if (m.chart.series[index + 1].show !== show) m.chart.setSeries(index + 1, {show: show});
                });
            });
        }
    }

    // Shows the new data of the enlarged plot; it stays as it is if the tab has no data for it any more.
    function updateModal(payload) {
        var m = state.modal;
        var plot = m && payload.plots.find(function (p) { return p.id === m.plot.id; });
        if (!plot) return;
        var described = function (t) { return [t.key, t.name, t.color]; };
        var sameLegend = JSON.stringify(m.plot.traces.map(described)) === JSON.stringify(plot.traces.map(described));
        m.hidden = logic.remapHidden(m.plot, plot, m.hidden);
        m.plot = plot;
        if (!sameLegend) {
            var scroll = modalLegend.scrollTop;
            buildLegend(plot);
            filterLegend();
            modalLegend.scrollTop = scroll;
        }
        applyHidden();
    }

    // Shows or hides traces. Stacked plots are stacked again without them.
    function applyHidden() {
        var m = state.modal;
        m.items.forEach(function (item, trace) { item.classList.toggle("is-off", m.hidden.has(trace)); });
        drawModalChart();
    }

    function buildLegend(plot) {
        var m = state.modal;
        modalLegend.textContent = "";
        m.items = new Map();
        var entries = plot.traces.map(function (t, index) { return {index: index, name: t.name, color: t.color}; });
        if (plot.style === "budget") entries.push({index: NET_TRACE, name: T.net_result, color: "#ffffff"});
        entries.forEach(function (entry) {
            var item = element("li", "tl-legend__item");
            var swatch = element("span", "tl-legend__swatch");
            swatch.style.background = entry.color;
            item.appendChild(swatch);
            item.appendChild(element("span", "tl-legend__name", entry.name));
            item.title = entry.name;
            item.addEventListener("click", function () {
                if (m.hidden.has(entry.index)) m.hidden.delete(entry.index);
                else m.hidden.add(entry.index);
                applyHidden();
            });
            item.addEventListener("dblclick", function () {
                // show only this one, or everything again if it is the only one shown
                var others = entries.filter(function (e) { return e.index !== entry.index; });
                var isolated = others.every(function (e) { return m.hidden.has(e.index); }) && !m.hidden.has(entry.index);
                m.hidden.clear();
                if (!isolated) others.forEach(function (e) { m.hidden.add(e.index); });
                applyHidden();
            });
            modalLegend.appendChild(item);
            m.items.set(entry.index, item);
        });
    }

    function openModal(plot) {
        closeModal();
        document.getElementById("modal-title").textContent = plot.title;
        modal.classList.remove("tl-modal--hidden");
        state.modal = {plot: plot, chart: null, hidden: new Set(), items: new Map()};
        legendFilter.value = "";
        buildLegend(plot);
        drawModalChart();
        document.getElementById("modal-close").focus();
    }

    function closeModal() {
        var m = state.modal;
        if (!m) return;
        if (m.chart) m.chart.destroy();
        state.modal = null;
        modal.classList.add("tl-modal--hidden");
    }

    function downloadPng() {
        var m = state.modal;
        if (!m || !m.chart) return;
        var source = m.chart.ctx.canvas;
        var ratio = source.width / m.chart.width;
        var titleHeight = Math.round(40 * ratio);
        var out = document.createElement("canvas");
        out.width = source.width;
        out.height = source.height + titleHeight;
        var ctx = out.getContext("2d");
        var background = getComputedStyle(document.documentElement).getPropertyValue("--panel").trim() || "#1b2723";
        ctx.fillStyle = background;
        ctx.fillRect(0, 0, out.width, out.height);
        ctx.fillStyle = TEXT_COLOR;
        ctx.font = "600 " + Math.round(18 * ratio) + "px system-ui, sans-serif";
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText(m.plot.title, out.width / 2, titleHeight / 2);
        ctx.drawImage(source, 0, titleHeight);
        out.toBlob(function (blob) {
            if (!blob) return;
            var link = document.createElement("a");
            link.href = URL.createObjectURL(blob);
            link.download = (m.plot.id || "graph") + ".png";
            document.body.appendChild(link);
            link.click();
            link.remove();
            setTimeout(function () { URL.revokeObjectURL(link.href); }, 1000);
        }, "image/png");
    }

    document.getElementById("modal-close").addEventListener("click", closeModal);
    document.getElementById("modal-backdrop").addEventListener("click", closeModal);
    document.getElementById("modal-download").addEventListener("click", downloadPng);
    document.addEventListener("keydown", function (e) {
        if (e.key === "Escape" && state.modal) {
            e.preventDefault();
            e.stopPropagation();
            closeModal();
        }
    }, true);
    function filterLegend() {
        var needle = legendFilter.value.trim().toLowerCase();
        if (!state.modal) return;
        state.modal.items.forEach(function (item) {
            item.hidden = needle !== "" && item.title.toLowerCase().indexOf(needle) < 0;
        });
    }
    legendFilter.addEventListener("input", filterLegend);
    window.addEventListener("resize", function () {
        var m = state.modal;
        if (m && m.chart) m.chart.setSize({width: chartWidth(modalChart), height: modalHeight()});
    });

    // ------------------------------------------------------------ controls and navigation

    // None can be chosen while the player only sees what they know in the game.
    function fillPerspectives() {
        document.getElementById("graphs-perspective-control").hidden = !meta.perspectives.length;
        perspectiveSelect.textContent = "";
        var galaxy = element("option", null, T.galaxy_default);
        galaxy.value = "";
        perspectiveSelect.appendChild(galaxy);
        meta.perspectives.forEach(function (option) {
            var el = element("option", null, option.label);
            el.value = String(option.value);
            perspectiveSelect.appendChild(el);
        });
        perspectiveSelect.value = state.perspective == null ? "" : String(state.perspective);
        if (perspectiveSelect.value === "" && state.perspective != null) state.perspective = null;
    }

    // The player may have met more empires, or changed the settings, since the page was loaded.
    function updatePerspectives(perspectives) {
        if (JSON.stringify(perspectives) === JSON.stringify(meta.perspectives)) return;
        meta.perspectives = perspectives;
        fillPerspectives();
    }

    function readLocation() {
        var params = new URLSearchParams(window.location.search);
        var tab = params.get("tab");
        state.tab = meta.tabs[tab] ? tab : Object.keys(meta.tabs)[0];
        var perspective = params.get("perspective");
        state.perspective = perspective !== null && perspective !== "" && !isNaN(Number(perspective)) ? Number(perspective) : null;
        titleElement.textContent = meta.tab_labels[state.tab] || state.tab;
        perspectiveSelect.value = state.perspective == null ? "" : String(state.perspective);
        if (perspectiveSelect.value === "" && state.perspective != null) state.perspective = null;
    }

    function navigate() {
        closeModal();
        readLocation();
        load();
    }

    perspectiveSelect.addEventListener("change", function () {
        var value = perspectiveSelect.value;
        var url = new URL(window.location.href);
        if (value === "") url.searchParams.delete("perspective");
        else url.searchParams.set("perspective", value);
        window.history.pushState({}, "", url.pathname + url.search);
        navigate();
    });

    normalizeBox.checked = state.normalize;
    normalizeBox.addEventListener("change", function () {
        state.normalize = normalizeBox.checked;
        try {
            localStorage.setItem(NORMALIZE_KEY, state.normalize ? "1" : "0");
        } catch (e) { /* the setting is kept for this page only */ }
        state.cards.forEach(function (card) {
            if (card.plot.style === "stacked") drawCard(card);
        });
        if (state.modal && state.modal.plot.style === "stacked") drawModalChart();
    });

    // The shell switches tabs in place and tells us (shell.js, dashNavigate); a tab link keeps the
    // chosen perspective.
    window.addEventListener("graphs:navigate", function () {
        var params = new URLSearchParams(window.location.search);
        if (state.perspective != null && !params.has("perspective")) {
            params.set("perspective", state.perspective);
            window.history.replaceState({}, "", window.location.pathname + "?" + params.toString());
        }
        navigate();
    });
    window.addEventListener("popstate", navigate);

    // live.js: a save was imported. The other tabs are asked for when they are opened (see load).
    document.addEventListener("dashboard:imported", revalidate);

    fillPerspectives();
    readLocation();
    load();
})();
