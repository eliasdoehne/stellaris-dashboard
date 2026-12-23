// Activity page (templates/activity_page.html): the live log and copying it,
// and reading the values of a save in the charts.
// Delegated on document so it keeps working after hx-boost swaps the body.
(function () {
    "use strict";
    var POLL_MS = 2000;
    var MAX_LINES = 600;
    var polling = false;

    function logSection() { return document.getElementById("activity-log"); }

    function atBottom(view) {
        return view.scrollHeight - view.scrollTop - view.clientHeight < 24;
    }

    function scrollToBottom(view) { view.scrollTop = view.scrollHeight; }

    function updateEmpty(section) {
        var list = section.querySelector("[data-log-lines]");
        section.querySelector("[data-log-empty]").hidden = list.children.length > 0;
    }

    function poll() {
        var section = logSection();
        if (!section || polling || document.visibilityState !== "visible") return;
        var view = section.querySelector("[data-log-view]");
        var list = section.querySelector("[data-log-lines]");
        var after = parseInt(section.getAttribute("data-log-seq") || "0", 10);
        var query = new URLSearchParams({after: after});
        var game = section.getAttribute("data-log-game");
        if (game) query.set("game", game);
        polling = true;
        fetch(section.getAttribute("data-log-url") + "?" + query, {headers: {"HX-Request": "true"}}).then(function (r) {
            if (!r.ok) throw new Error(r.status);
            var seq = parseInt(r.headers.get("X-Log-Seq"), 10);
            return r.text().then(function (html) {
                if (!section.isConnected) return;
                section.setAttribute("data-log-seq", seq < after ? 0 : seq);
                if (seq < after) {
                    // the dashboard restarted: show its new log with the next poll
                    list.replaceChildren();
                    updateEmpty(section);
                    return;
                }
                if (!html.trim()) return;
                var follow = atBottom(view);
                var tpl = document.createElement("template");
                tpl.innerHTML = html;
                tpl.content.querySelectorAll(".log-line").forEach(function (li) { li.classList.add("is-new"); });
                list.appendChild(tpl.content);
                while (list.children.length > MAX_LINES) list.removeChild(list.firstElementChild);
                updateEmpty(section);
                if (follow) scrollToBottom(view);
                else section.querySelector("[data-log-follow]").hidden = false;
            });
        }).catch(function () { /* try again with the next poll */ })
            .then(function () { polling = false; });
    }

    function init() {
        var section = logSection();
        if (!section || section.hasAttribute("data-log-ready")) return;
        section.setAttribute("data-log-ready", "");
        scrollToBottom(section.querySelector("[data-log-view]"));
    }

    setInterval(poll, POLL_MS);
    document.addEventListener("DOMContentLoaded", init);
    document.addEventListener("htmx:load", init);

    function copyText(text) {
        if (navigator.clipboard && window.isSecureContext) return navigator.clipboard.writeText(text);
        var area = document.createElement("textarea");
        area.value = text;
        area.style.position = "fixed";
        area.style.opacity = "0";
        document.body.appendChild(area);
        area.select();
        try { document.execCommand("copy"); } finally { document.body.removeChild(area); }
        return Promise.resolve();
    }

    document.addEventListener("click", function (e) {
        var section = logSection();
        if (e.target.closest("[data-log-follow]") && section) {
            scrollToBottom(section.querySelector("[data-log-view]"));
            e.target.closest("[data-log-follow]").hidden = true;
            return;
        }
        var copyValue = e.target.closest("[data-copy-text]");
        if (copyValue) {
            copyText(copyValue.getAttribute("data-copy-text") || "").then(function () {
                copyValue.classList.add("is-done");
                setTimeout(function () { copyValue.classList.remove("is-done"); }, 1500);
            });
            return;
        }
        var copy = e.target.closest("[data-log-copy]");
        if (copy && section) {
            var lines = Array.prototype.map.call(section.querySelectorAll(".log-line"), function (li) {
                var detail = li.querySelector(".log-detail");
                var head = [".log-time", ".log-level", ".log-src", ".log-msg"].map(function (sel) {
                    var el = li.querySelector(sel);
                    return el ? el.textContent.trim() : "";
                }).join("  ");
                return detail ? head + "\n" + detail.textContent : head;
            });
            copyText(lines.join("\n")).then(function () {
                copy.classList.add("is-done");
                setTimeout(function () { copy.classList.remove("is-done"); }, 1500);
            });
        }
    });

    document.addEventListener("scroll", function (e) {
        var view = e.target;
        if (view.matches && view.matches("[data-log-view]") && atBottom(view)) {
            var follow = view.parentElement.querySelector("[data-log-follow]");
            if (follow) follow.hidden = true;
        }
    }, true);

    // ---- Charts of the imported saves (import_charts.py): all of them show the save under the pointer, or the
    // one chosen with the arrow keys, else the latest import.
    var TOTAL_TIME = 1; // the chart over the date that shows the import time
    var pointer = null; // the last position of the mouse, for charts that are replaced under it

    function chartData(section) {
        if (!section._charts) {
            section._charts = {
                points: JSON.parse(section.dataset.points),
                latest: Number(section.dataset.latest),
                index: null, // of the save that is shown, null for the latest import
                bin: null, // of the histogram
                byKey: false, // chosen with the arrow keys
            };
        }
        return section._charts;
    }

    // The save with an index, or the latest import for null. `bin`: a bar of the histogram that is pointed at instead.
    function show(section, index, bin) {
        var data = chartData(section);
        if (data.index === index && data.bin === bin) return;
        data.index = index;
        data.bin = bin;
        var reading = index !== null;
        var point = data.points[reading ? index : data.latest];
        var values = {date: point[1], name: point[2], total: point[3][TOTAL_TIME][1], parse: point[4][0], update: point[4][1]};
        section.classList.toggle("is-reading", reading || bin !== null);
        section.classList.toggle("is-reading-save", reading);
        section.querySelectorAll("[data-read]").forEach(function (el) { el.textContent = values[el.dataset.read]; });
        section.querySelectorAll("[data-chart]").forEach(function (chart) {
            var value = point[3][Number(chart.dataset.chart)];
            var cursor = chart.querySelector(".act-cursor"), dot = chart.querySelector(".act-point");
            chart.querySelector("[data-chart-value]").textContent = value[1];
            cursor.hidden = !reading;
            dot.hidden = !reading || value[0] === null;
            cursor.style.left = dot.style.left = point[0] + "%";
            dot.style.top = (value[0] || 0) + "%";
        });
        section.querySelectorAll(".act-bar").forEach(function (bar) {
            bar.classList.toggle("is-current", bar.dataset.bin !== undefined
                ? Number(bar.dataset.bin) === (bin !== null ? bin : point[5])
                : bin !== null || Number(bar.dataset.save) === index);
        });
        var shown = bin === null ? null : section.querySelector('[data-bin="' + bin + '"]');
        [["[data-bin-count]", "count"], ["[data-bin-text]", "text"]].forEach(function (part) {
            var el = section.querySelector(part[0]);
            el.textContent = shown ? shown.dataset[part[1]] : el.dataset.rest;
        });
    }

    // the values are outside of the live region, whose text screen readers read when it changes
    function announce(section) {
        var texts = section.classList.contains("is-reading-save") ? Array.prototype.map.call(
            section.querySelectorAll("[data-chart]"), function (chart) {
                return chart.querySelector(".act-chart-label").textContent + " " + chart.querySelector("[data-chart-value]").textContent;
            }) : [];
        section.querySelector("[data-read-values]").textContent = texts.join(", ");
    }

    function showSave(section, index) { show(section, index, null); }

    function readPointer() {
        var sections = document.querySelectorAll("[data-import-charts]");
        if (!sections.length) return;
        var target = pointer && document.elementFromPoint(pointer.x, pointer.y);
        var bar = target && target.closest(".act-bar"), plot = target && target.closest("[data-chart] .act-plot");
        sections.forEach(function (section) {
            var data = chartData(section);
            if (!(bar || plot) || !section.contains(bar || plot)) {
                // elsewhere on the page, the pointer must not undo the arrow keys
                if (!data.byKey) showSave(section, null);
                return;
            }
            data.byKey = false;
            if (bar && bar.dataset.bin !== undefined) return show(section, null, Number(bar.dataset.bin));
            if (bar) return showSave(section, Number(bar.dataset.save));
            var box = plot.getBoundingClientRect();
            showSave(section, window.dashboardLogic.nearestSave(data.points, pointer.x - box.left, box.width));
        });
    }

    // The total size of the backups of a game at the in-game date under the pointer, or of the game that is
    // pointed at in the list.
    function readBackups() {
        var section = document.querySelector("[data-backup-chart]");
        if (!section) return;
        var target = pointer && document.elementFromPoint(pointer.x, pointer.y);
        var plot = section.querySelector(".act-plot"), row = target && target.closest("[data-backup-game]");
        var cursor = plot.querySelector(".act-cursor"), dot = plot.querySelector(".act-point");
        var lines = section._lines = section._lines || JSON.parse(section.dataset.points); // [game ID, name, points]
        var line = -1, point = ["", "", "", ""];
        if (target && plot.contains(target)) {
            var box = plot.getBoundingClientRect();
            var found = window.dashboardLogic.nearestBackup(
                lines.map(function (l) { return l[2]; }), pointer.x - box.left, pointer.y - box.top, box.width, box.height);
            line = found[0];
            point = lines[line][2][found[1]];
        } else if (row) {
            line = lines.findIndex(function (l) { return l[0] === row.dataset.backupGame; });
            if (line >= 0) point = lines[line][2][lines[line][2].length - 1];
        }
        cursor.hidden = dot.hidden = line < 0;
        cursor.style.left = dot.style.left = point[0] + "%";
        dot.style.top = point[1] + "%";
        section.classList.toggle("is-reading", line >= 0);
        plot.querySelectorAll(".act-line, .act-dots").forEach(function (path, index) {
            path.classList.toggle("is-current", index === line);
        });
        var name = section.querySelector("[data-backup-name]"); // only with several games
        if (name) name.textContent = line < 0 ? "" : lines[line][1];
        section.querySelector("[data-backup-date]").textContent = point[3];
        section.querySelector("[data-backup-size]").textContent = point[2];
    }

    ["pointermove", "pointerdown"].forEach(function (type) {
        document.addEventListener(type, function (e) {
            pointer = {x: e.clientX, y: e.clientY};
            readPointer();
            readBackups();
        });
    });
    document.documentElement.addEventListener("pointerleave", function (e) {
        pointer = null;
        if (e.pointerType === "touch") return; // the finger was lifted: keep the values until the next tap
        readPointer();
        readBackups();
    });
    // Only for new charts: the status is replaced all the time, which must not undo the arrow keys
    document.addEventListener("htmx:load", function (e) {
        function isNew(selector) { return e.target.matches(selector) || e.target.querySelector(selector); }
        if (!pointer) return;
        if (isNew("[data-import-charts]")) readPointer();
        if (isNew("[data-backup-chart]")) readBackups();
    });

    document.addEventListener("keydown", function (e) {
        var grid = e.target.closest && e.target.closest(".act-chart-grid");
        if (!grid || e.ctrlKey || e.metaKey || e.altKey) return;
        var section = grid.closest("[data-import-charts]"), data = chartData(section);
        var last = data.points.length - 1, index = data.index === null ? data.latest : data.index;
        if (e.key === "ArrowLeft") index = data.index === null ? index : Math.max(0, index - 1);
        else if (e.key === "ArrowRight") index = Math.min(last, index + 1);
        else if (e.key === "Home") index = 0;
        else if (e.key === "End") index = last;
        else if (e.key === "Escape") index = null;
        else return;
        e.preventDefault();
        data.byKey = index !== null;
        showSave(section, index);
        announce(section);
    });
    document.addEventListener("focusout", function (e) {
        var grid = e.target.closest && e.target.closest(".act-chart-grid");
        if (!grid) return;
        showSave(grid.closest("[data-import-charts]"), null);
        announce(grid.closest("[data-import-charts]"));
    });
})();
