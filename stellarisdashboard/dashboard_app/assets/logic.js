// The logic of the graphs page and the galaxy map that needs no page: dates, owners and stacking.
//
// A plain script that defines window.dashboardLogic. Pages load it before the scripts that use it, and
// Node loads it with require() for the tests in test/js.
(function () {
    "use strict";

    var START_YEAR = 2200;
    var DAYS_PER_YEAR = 360; // 12 months of 30 days
    var NET_TRACE = -1; // the index of the net result line of a budget in the legend

    function pad(n, width) {
        return String(n).padStart(width, "0");
    }

    // The in-game date of a day count, as in datamodel.days_to_date. A part of a day is cut off towards
    // 2200.01.01, also before that date.
    function daysToDate(days) {
        days = Math.trunc(days);
        var year = Math.floor(days / DAYS_PER_YEAR);
        var dayOfYear = days - DAYS_PER_YEAR * year;
        var month = Math.floor(dayOfYear / 30);
        return pad(START_YEAR + year, 4) + "." + pad(month + 1, 2) + "." + pad(dayOfYear - 30 * month + 1, 2);
    }

    // As in datamodel.date_to_days
    function dateToDays(date) {
        var parts = date.split(".").map(Number);
        return DAYS_PER_YEAR * (parts[0] - START_YEAR) + 30 * (parts[1] - 1) + parts[2] - 1;
    }

    // The key of the country that owns a system at a date, or null. changes: flat (day, key) pairs.
    function ownerAt(changes, days) {
        var owner = null;
        for (var j = 0; j < changes.length && changes[j] <= days; j += 2) owner = changes[j + 1];
        return owner;
    }

    // The dates of the frames of a timelapse: every step from start on, and the end.
    function timelapseDays(start, end, step) {
        var days = [];
        for (var day = start; day < end; day += step) days.push(day);
        days.push(end);
        return days;
    }

    // The layers that are drawn for the traces of a plot: one per trace, two for a budget item that is
    // both income and expense. Stacked plots and budgets get their cumulative values here, with the
    // hidden traces left out.
    function buildLayers(plot, hidden, normalize) {
        var count = plot.x.length;
        var visible = [];
        plot.traces.forEach(function (trace, index) {
            if (!hidden.has(index)) visible.push({trace: trace, index: index});
        });
        var layers = [];
        if (plot.style === "line") {
            visible.forEach(function (entry) {
                layers.push({trace: entry.index, group: null, values: entry.trace.y});
            });
            return {layers: layers, net: null};
        }
        var totals = null;
        if (normalize && plot.style === "stacked") {
            totals = new Array(count).fill(0);
            visible.forEach(function (entry) {
                entry.trace.y.forEach(function (v, i) { totals[i] += v || 0; });
            });
        }
        var sums = {pos: new Array(count).fill(0), neg: new Array(count).fill(0)};
        var net = plot.style === "budget" && !hidden.has(NET_TRACE) ? new Array(count).fill(0) : null;

        function addLayer(group, source, entry, scale) {
            var sum = sums[group];
            var values = new Array(count);
            for (var i = 0; i < count; i++) {
                var v = source[i] || 0;
                if (scale) v = scale[i] ? (v / scale[i]) * 100 : 0;
                sum[i] += v;
                values[i] = sum[i];
            }
            layers.push({trace: entry.index, group: group, values: values});
        }

        visible.forEach(function (entry) {
            var y = entry.trace.y;
            var min = 0, max = 0;
            for (var i = 0; i < count; i++) {
                var v = y[i] || 0;
                if (v < min) min = v;
                if (v > max) max = v;
                if (net) net[i] += v;
            }
            if (plot.style === "stacked") {
                addLayer("pos", y, entry, totals);
            } else if (min < 0 && max > 0) {
                // an item that is income at times and expense at others: both parts, one legend entry
                addLayer("pos", y.map(function (v) { return v > 0 ? v : 0; }), entry);
                addLayer("neg", y.map(function (v) { return v < 0 ? v : 0; }), entry);
            } else {
                addLayer(min < 0 ? "neg" : "pos", y, entry);
            }
        });
        return {layers: layers, net: net};
    }

    var logic = {
        START_YEAR: START_YEAR,
        DAYS_PER_YEAR: DAYS_PER_YEAR,
        NET_TRACE: NET_TRACE,
        daysToDate: daysToDate,
        dateToDays: dateToDays,
        ownerAt: ownerAt,
        timelapseDays: timelapseDays,
        buildLayers: buildLayers,
    };
    if (typeof module === "object") module.exports = logic;
    else window.dashboardLogic = logic;
})();
