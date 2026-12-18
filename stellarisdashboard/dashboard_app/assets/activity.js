// Activity page (templates/activity_page.html): the live log with its filters,
// copy and download, and keeping expanded import rows open when the list refreshes.
// Delegated on document so it keeps working after hx-boost swaps the body.
(function () {
    "use strict";
    var POLL_MS = 2000;
    var MAX_LINES = 600;
    var polling = false;
    var logGen = 0;
    var logNeedsReload = false;

    function logSection() { return document.getElementById("activity-log"); }

    function filters(section) {
        var form = section.querySelector("[data-log-filters]");
        var level = form.querySelector("[data-log-level].is-active");
        var general = form.querySelector("input[name=general]");
        return {
            game: section.getAttribute("data-log-game") || "",
            level: level ? level.getAttribute("data-log-level") : "all",
            details: form.querySelector("input[name=details]").checked ? "1" : "0",
            general: !general || general.checked ? "1" : "0",  // no checkbox: the whole dashboard
            q: form.querySelector("input[name=q]").value.trim()
        };
    }

    function query(params) {
        var q = new URLSearchParams();
        Object.keys(params).forEach(function (k) { if (params[k] !== "" && params[k] != null) q.set(k, params[k]); });
        return q.toString();
    }

    function atBottom(view) {
        return view.scrollHeight - view.scrollTop - view.clientHeight < 24;
    }

    function scrollToBottom(view) { view.scrollTop = view.scrollHeight; }

    function updateDownload(section) {
        var a = section.querySelector("[data-log-download]");
        if (a) a.href = section.getAttribute("data-log-text-url") + "?" + query(filters(section));
    }

    function updateEmpty(section) {
        var list = section.querySelector("[data-log-lines]");
        section.querySelector("[data-log-empty]").hidden = list.children.length > 0;
    }

    function fetchLines(section, after) {
        var params = filters(section);
        if (after) params.after = after;
        return fetch(section.getAttribute("data-log-url") + "?" + query(params), {headers: {"HX-Request": "true"}})
            .then(function (r) {
                if (!r.ok) throw new Error(r.status);
                var seq = r.headers.get("X-Log-Seq");
                return r.text().then(function (html) { return {html: html, seq: seq}; });
            });
    }

    function reload(section) {
        var view = section.querySelector("[data-log-view]");
        var gen = ++logGen;
        logNeedsReload = false;
        return fetchLines(section, 0).then(function (res) {
            if (gen !== logGen || !section.isConnected) return;
            section.querySelector("[data-log-lines]").innerHTML = res.html;
            if (res.seq) section.setAttribute("data-log-seq", res.seq);
            updateEmpty(section);
            updateDownload(section);
            scrollToBottom(view);
            section.querySelector("[data-log-follow]").hidden = true;
        }).catch(function () {
            if (gen === logGen) logNeedsReload = true;
        });
    }

    function poll() {
        var section = logSection();
        if (!section || polling || document.visibilityState !== "visible") return;
        if (logNeedsReload) {
            polling = true;
            reload(section).then(function () { polling = false; });
            return;
        }
        var view = section.querySelector("[data-log-view]");
        var list = section.querySelector("[data-log-lines]");
        var follow = atBottom(view);
        var gen = logGen;
        var curSeq = parseInt(section.getAttribute("data-log-seq") || "0", 10);
        polling = true;
        fetchLines(section, curSeq).then(function (res) {
            if (gen !== logGen || !section.isConnected) return;
            var nextSeq = res.seq !== null ? parseInt(res.seq, 10) : NaN;
            if (!isNaN(nextSeq) && nextSeq < curSeq) {
                // dashboard restarted and reset its log sequence counter
                reload(section);
                return;
            }
            if (res.seq) section.setAttribute("data-log-seq", res.seq);
            if (!res.html.trim()) return;
            var tpl = document.createElement("template");
            tpl.innerHTML = res.html;
            tpl.content.querySelectorAll(".log-line").forEach(function (li) { li.classList.add("is-new"); });
            list.appendChild(tpl.content);
            while (list.children.length > MAX_LINES) list.removeChild(list.firstElementChild);
            updateEmpty(section);
            if (follow) scrollToBottom(view);
            else section.querySelector("[data-log-follow]").hidden = false;
        }).catch(function () { /* try again with the next poll */ })
            .then(function () { polling = false; });
    }

    function init() {
        var section = logSection();
        if (!section || section.hasAttribute("data-log-ready")) return;
        section.setAttribute("data-log-ready", "");
        scrollToBottom(section.querySelector("[data-log-view]"));
        updateDownload(section);
    }

    setInterval(poll, POLL_MS);
    document.addEventListener("DOMContentLoaded", init);
    document.addEventListener("htmx:load", init);

    var searchTimer = null;
    document.addEventListener("input", function (e) {
        var section = e.target.closest && e.target.closest("#activity-log");
        if (!section || e.target.name !== "q") return;
        clearTimeout(searchTimer);
        searchTimer = setTimeout(function () { reload(section); }, 250);
    });
    document.addEventListener("change", function (e) {
        var section = e.target.closest && e.target.closest("#activity-log");
        if (section && (e.target.name === "details" || e.target.name === "general")) reload(section);
    });

    function setLevel(section, level) {
        section.querySelectorAll("[data-log-level]").forEach(function (b) {
            var on = b.getAttribute("data-log-level") === level;
            b.classList.toggle("is-active", on);
            b.setAttribute("aria-pressed", on ? "true" : "false");
        });
        return reload(section);
    }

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
        var levelButton = e.target.closest("[data-log-level]");
        if (levelButton && section) { setLevel(section, levelButton.getAttribute("data-log-level")); return; }
        if (e.target.closest("[data-log-show-problems]") && section) {
            e.preventDefault();
            var qInput = section.querySelector("input[name=q]");
            if (qInput) qInput.value = "";
            setLevel(section, "problems").then(function () { section.scrollIntoView({behavior: "smooth", block: "start"}); });
            return;
        }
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
                var head = [".log-time", ".log-level", ".log-msg"].map(function (sel) {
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
