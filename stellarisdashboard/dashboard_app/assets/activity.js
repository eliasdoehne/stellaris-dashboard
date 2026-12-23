// Activity page (templates/activity_page.html): the live log and copying it,
// and keeping expanded import rows open when the list refreshes.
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

    // A refreshed list of imports keeps the rows open that were open.
    var openImports = null;
    document.addEventListener("htmx:beforeSwap", function (e) {
        if (e.detail.shouldSwap && e.detail.target && e.detail.target.id === "activity-imports") {
            openImports = Array.prototype.map.call(
                e.detail.target.querySelectorAll("details[data-import-key][open]"),
                function (d) { return d.getAttribute("data-import-key"); });
        }
    });
    document.addEventListener("htmx:afterSwap", function (e) {
        if (!openImports) return;
        var reqPath = e.detail.requestConfig && e.detail.requestConfig.path;
        var isImports = (e.detail.target && e.detail.target.id === "activity-imports")
            || (reqPath && reqPath.indexOf("/activity/imports") !== -1);
        if (!isImports) return;
        openImports.forEach(function (key) {
            var d = document.querySelector('#activity-imports details[data-import-key="' + key + '"]');
            if (d) d.open = true;
        });
        openImports = null;
    });
})();
