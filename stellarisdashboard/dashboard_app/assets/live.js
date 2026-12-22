// Live refresh: tells the page when a save of its game was imported.
//
// The status chip in the topbar polls the server anyway (_run_chip.html). When its import number changes,
// this dispatches one "dashboard:imported" event on the document, and each page loads its own data again
// (graphs.js, galaxy_map.js, overview.js, ledger.js, ...). A hidden tab gets the event once it is visible.
(function () {
    "use strict";
    var logic = window.dashboardLogic;
    var page = null; // what the page on screen shows: {shell, importNumber, refreshedAt}

    function check() {
        var element = document.getElementById("run-chip");
        if (!element) return;
        var chip = {
            importNumber: element.dataset.import,
            importing: element.classList.contains("run-chip--importing"),
        };
        var shell = document.getElementById("shell");
        if (!page || page.shell !== shell || chip.importNumber === "") {
            // a page that was just loaded, or a dashboard that was just restarted
            page = {shell: shell, importNumber: chip.importNumber, refreshedAt: page && page.shell === shell ? page.refreshedAt : 0};
            return;
        }
        if (!logic.isRefreshDue(page, chip, Date.now(), document.visibilityState === "visible")) return;
        page.importNumber = chip.importNumber;
        page.refreshedAt = Date.now();
        var date = element.querySelector(".stardate");
        var shown = document.querySelector(".game-switch > summary .game-switch-meta");
        if (date && shown) shown.textContent = date.textContent;
        document.dispatchEvent(new CustomEvent("dashboard:imported"));
    }

    // Fetches a page of the dashboard as a document.
    window.dashboardFetchPage = function (url, signal) {
        return fetch(url, {signal: signal, headers: {"Accept": "text/html"}}).then(function (response) {
            if (!response.ok) throw new Error(response.status);
            return response.text();
        }).then(function (text) {
            return new DOMParser().parseFromString(text, "text/html");
        });
    };

    document.addEventListener("htmx:afterSettle", check); // the chip or the page was swapped
    document.addEventListener("visibilitychange", check);
    document.addEventListener("DOMContentLoaded", check);
})();
