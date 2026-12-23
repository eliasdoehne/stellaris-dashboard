// Overview: refreshing after an import, and the KPI tiles: hovering a chart moves a cursor and dot to the
// nearest sample and shows its date and value. Delegated on document so it survives hx-boost swaps.
(function () {
    "use strict";

    function points(plot) {
        plot._points = plot._points || JSON.parse(plot.dataset.points);
        return plot._points;
    }

    // Show a sample, or the last one without a readout for null
    function read(plot, sample) {
        var all = points(plot), point = all[sample === null ? all.length - 1 : sample];
        var tile = plot.closest(".kpi-tile"), cursor = plot.querySelector(".act-cursor"), dot = plot.querySelector(".act-point");
        plot.classList.toggle("is-hovered", sample !== null);
        tile.classList.toggle("is-reading", sample !== null);
        tile.querySelector(".kpi-readout").textContent = sample === null ? "" : point[2];
        cursor.hidden = sample === null;
        cursor.style.left = dot.style.left = point[0] + "%";
        dot.style.top = point[1] + "%";
    }

    function resetOthers(plot) {
        document.querySelectorAll(".kpi-tile .act-plot.is-hovered").forEach(function (p) { if (p !== plot) read(p, null); });
    }

    document.addEventListener("pointermove", function (e) {
        var plot = e.target.closest && e.target.closest(".kpi-tile .act-plot");
        resetOthers(plot);
        if (!plot) return;
        var box = plot.getBoundingClientRect();
        read(plot, window.dashboardLogic.nearestSave(points(plot), e.clientX - box.left, box.width));
    });

    document.documentElement.addEventListener("pointerleave", function (e) {
        if (e.pointerType !== "touch") resetOthers(null); // the finger was lifted: keep the value until the next tap
    });
    document.addEventListener("pointercancel", function () { resetOthers(null); }); // it scrolls the page instead

    // After an import: the new content in place of the old, with the open menu and the keyboard focus kept.
    var inflight = null;

    function controls(overview) { return Array.prototype.slice.call(overview.querySelectorAll("a, summary")); }

    document.addEventListener("dashboard:imported", function () {
        var current = document.querySelector(".overview");
        if (!current) return;
        if (inflight) inflight.abort();
        inflight = new AbortController();
        window.dashboardFetchPage(window.location.href, inflight.signal).then(function (doc) {
            var next = doc.querySelector(".overview");
            if (!next || !current.isConnected) return;
            var focused = controls(current).indexOf(document.activeElement);
            var menu = next.querySelector(".overview-pick");
            if (menu) menu.open = Boolean(current.querySelector(".overview-pick[open]"));
            current.replaceWith(next);
            if (window.htmx) window.htmx.process(next);
            if (focused >= 0 && controls(next)[focused]) controls(next)[focused].focus({preventScroll: true});
        }).catch(function () { /* aborted or offline: the page stays as it is until the next import */ });
    });
})();
