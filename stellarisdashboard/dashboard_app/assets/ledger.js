// Event ledger client. Three parts:
//  1. when htmx swaps a year in place, "Show fewer" keeps the year's footer under the
// pointer (so collapsing doesn't strand the reader further down), and keyboard focus stays in
// the year when the clicked link is gone. Delegated on document so it survives hx-boost swaps.
(function () {
    "use strict";
    var pending = null;

    // htmx:beforeRequest fires on the clicked link, htmx:beforeSwap on the section it replaces
    document.addEventListener("htmx:beforeRequest", function (e) {
        var link = e.detail.elt;
        if (link.closest(".ledger-year-foot")) pending = {link: link};
    });

    document.addEventListener("htmx:beforeSwap", function (e) {
        var target = e.detail.target;
        if (!pending || !pending.link.isConnected || !target.contains(pending.link)) return;
        var link = pending.link;
        pending.id = target.id;
        pending.top = link.hasAttribute("data-keep-in-view") ? link.getBoundingClientRect().top : null;
        pending.hadFocus = document.activeElement === link;
    });

    document.addEventListener("htmx:afterSwap", function () {
        if (!pending || !pending.id) return;
        var p = pending;
        pending = null;
        var section = document.getElementById(p.id);
        if (!section) return;
        var foot = section.querySelector(".ledger-year-foot") || section.lastElementChild;
        if (p.top !== null && foot) window.scrollBy(0, foot.getBoundingClientRect().top - p.top);
        // htmx refocuses a link with the same id; otherwise land on the year's other link
        if (p.hadFocus && (!document.activeElement || document.activeElement === document.body)) {
            var next = section.querySelector(".ledger-year-foot a");
            if (next) next.focus({preventScroll: true});
        }
    });
})();

// 2. Region swaps. Filter changes (detail level, categories, order, decade jumps, "Back to the galaxy", the Galaxy /
// Your empire links in the sidebar) replace only the .ledger region instead of the whole body: fetch the
// same URL the link points to (links keep their real hrefs, so without JS they still navigate), swap the
// region and push the URL. Back and forward refetch the region. Anything unexpected falls back to a normal
// page load. Much cheaper than an hx-boost body swap, which also runs htmx's per-element cleanup,
// re-processes the whole page and snapshots it for the history cache.
(function () {
    "use strict";
    var logic = window.dashboardLogic;
    var inflight = null;

    function region() { return document.querySelector(".ledger"); }
    function key(loc) { return loc.pathname + loc.search; }

    // remember which URL the region on screen belongs to (a boosted visit or a fresh load leaves it unset)
    function stamp() {
        var r = region();
        if (r && !r.sdKey) r.sdKey = key(window.location);
    }

    function linksIn(box) { return box.matches("a") ? [box] : Array.prototype.slice.call(box.querySelectorAll("a")); }

    function focusPosition() {
        var active = document.activeElement;
        var box = active && active.closest && active.closest("[data-ledger-nav]");
        if (!box) return null;
        return {
            box: Array.prototype.indexOf.call(document.querySelectorAll("[data-ledger-nav]"), box),
            link: linksIn(box).indexOf(active)
        };
    }

    function restoreFocus(pos) {
        if (!pos || (document.activeElement && document.activeElement !== document.body)) return;
        var box = document.querySelectorAll("[data-ledger-nav]")[pos.box];
        var link = box && linksIn(box)[pos.link];
        if (link) link.focus({preventScroll: true});
    }

    // page chrome outside the region that depends on the filters: breadcrumb, sidebar scope links
    function syncChrome(doc) {
        [".breadcrumb", ".rail-sub[data-ledger-nav]"].forEach(function (selector) {
            var current = document.querySelector(selector);
            var next = doc.querySelector(selector);
            if (!current || !next || current.outerHTML === next.outerHTML) return;
            current.replaceWith(next);
            if (window.htmx) window.htmx.process(next);
        });
    }

    function show(doc, url, scrollY) {
        var next = doc.querySelector(".ledger");
        var current = region();
        if (!next || !current) throw new Error("no ledger in the response");
        var focus = focusPosition();
        next.sdKey = key(url);
        document.title = doc.title;
        current.replaceWith(next);
        syncChrome(doc);
        if (window.htmx) window.htmx.process(next);
        restoreFocus(focus);
        var target = url.hash && document.getElementById(decodeURIComponent(url.hash.slice(1)));
        if (target) target.scrollIntoView();
        else window.scrollTo(0, scrollY || 0);
        document.dispatchEvent(new CustomEvent("ledger:swapped"));
    }

    // mode: "push" (a clicked link), or "pop" (back / forward) and "refresh": the URL is already the new one
    function go(url, mode, scrollY) {
        if (inflight) inflight.abort();
        var controller = inflight = new AbortController();
        region().setAttribute("aria-busy", "true");
        window.dashboardFetchPage(url.href, controller.signal).then(function (doc) {
            if (mode === "push") {
                history.replaceState(Object.assign({}, history.state, {sdScroll: window.scrollY}), "");
                history.pushState({sdLedger: true}, "", url.pathname + url.search + url.hash);
            }
            show(doc, url, scrollY);
            if (mode === "refresh") region().querySelector(".ledger-timeline").focus({preventScroll: true});
            inflight = null;
        }).catch(function (error) {
            if (error && error.name === "AbortError") return;
            window.location.href = url.href;
        });
    }

    document.addEventListener("click", function (e) {
        if (e.defaultPrevented || e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
        var link = e.target.closest && e.target.closest("a[href]");
        if (!link || !link.closest("[data-ledger-nav]") || !window.fetch || !window.URL) return;
        stamp();
        var url = new URL(link.href, window.location.href);
        if (!region() || link.target || url.origin !== window.location.origin || url.pathname !== window.location.pathname) return;
        e.preventDefault();
        // capture phase and stopPropagation: the sidebar links are also hx-boost links, which must not fire
        e.stopPropagation();
        if (link.closest(".rail")) document.documentElement.classList.remove("drawer-open");
        if (key(url) === key(window.location) && !url.hash) return;
        go(url, "push");
    }, true);

    // back / forward between regions of the same ledger page; capture phase and stopImmediatePropagation,
    // so htmx's own history handler (which would reload the page) does not also run
    window.addEventListener("popstate", function (e) {
        var current = region();
        if (!current || !current.sdKey) return;
        if (window.location.pathname !== current.sdKey.split("?")[0] || key(window.location) === current.sdKey) return;
        e.stopImmediatePropagation();
        go(new URL(window.location.href), "pop", e.state && e.state.sdScroll);
    }, true);

    // After an import (live.js): refresh the region if that changes nothing for the reader, else offer it.
    var TOP_PX = 40;

    // Whether something of the region is in use that would move or get lost.
    function isInUse(r) {
        var active = document.activeElement;
        var selection = window.getSelection();
        return window.scrollY > TOP_PX || r.sdExtended || Boolean(r.querySelector("details[open]")) ||
            (r.contains(active) && !active.matches("[data-ledger-nav] *, .ledger-timeline")) ||
            (!selection.isCollapsed && r.contains(selection.anchorNode)) ||
            Boolean(document.querySelector(".preview-card:not([hidden])"));
    }

    document.addEventListener("dashboard:imported", function () {
        var current = region();
        if (!current || inflight) return; // a region that is on its way is a new one
        var url = new URL(window.location.href);
        url.hash = "";
        var controller = inflight = new AbortController();
        window.dashboardFetchPage(url.href, controller.signal).then(function (doc) {
            inflight = null;
            var next = doc.querySelector(".ledger");
            if (!next || region() !== current) return;
            if (logic.startsWithLatestEvents(url.search) && !isInUse(current)) {
                show(doc, url, window.scrollY);
            } else {
                current.querySelector("[data-ledger-news]").hidden = next.dataset.rows === current.dataset.rows;
            }
        }).catch(function () {
            if (inflight === controller) inflight = null; // offline: the page stays as it is until the next import
        });
    });

    document.addEventListener("click", function (e) {
        if (!e.target.closest || !e.target.closest("[data-ledger-news]")) return;
        var url = new URL(window.location.href);
        url.hash = "";
        go(url, "refresh", logic.startsWithLatestEvents(url.search) ? 0 : window.scrollY);
    });

    // years that were expanded or appended are not part of the page's own content
    document.addEventListener("htmx:beforeSwap", function (e) {
        var r = region();
        if (r && r.contains(e.detail.target)) r.sdExtended = true;
    });

    document.addEventListener("htmx:afterSettle", stamp);
    document.addEventListener("DOMContentLoaded", stamp);
    stamp();
})();

// 3. Leaving a large ledger (the pager appends years without limit): htmx runs cleanup per removed
// element, which took ~0.7 s on a 40,000 element page. Dropping the timeline natively first is much cheaper.
document.addEventListener("htmx:beforeSwap", function (e) {
    if (e.detail.shouldSwap === false || e.detail.isError) return;
    var timeline = document.querySelector(".ledger-timeline");
    if (timeline && e.detail.target.contains(timeline)) timeline.replaceChildren();
});

// The decade scrubber highlights the decades of the years on screen, as the reader scrolls and pages append.
// An IntersectionObserver reports which year sections are visible below the sticky toolbar: no scroll handler,
// no layout reads while scrolling. Rebuilt when the sections change (a region swap, an appended page, an expanded year).
(function () {
    "use strict";
    var observer = null;
    var visible = new Set();
    var queued = false;

    function apply() {
        queued = false;
        var decades = {};
        visible.forEach(function (section) {
            if (section.isConnected) decades[Math.floor(section.id.slice(1) / 10) * 10] = true;
        });
        document.querySelectorAll(".scrub[data-decade]").forEach(function (link) {
            link.classList.toggle("is-in-view", !!decades[link.dataset.decade]);
        });
    }

    function onChange(entries) {
        entries.forEach(function (entry) {
            if (entry.isIntersecting) visible.add(entry.target);
            else visible.delete(entry.target);
        });
        if (!queued) {
            queued = true;
            requestAnimationFrame(apply);
        }
    }

    function setup() {
        if (observer) observer.disconnect();
        visible = new Set();
        if (!window.IntersectionObserver || !document.querySelector(".scrub[data-decade]")) return;
        var toolbar = document.querySelector(".ledger-toolbar");
        // the toolbar sticks below the topbar: what is hidden behind it does not count as on screen
        var hidden = toolbar ? Math.ceil(parseFloat(getComputedStyle(toolbar).top) || 0) + toolbar.offsetHeight : 0;
        observer = new IntersectionObserver(onChange, {rootMargin: -hidden + "px 0px 0px 0px"});
        document.querySelectorAll(".ledger-year").forEach(function (section) { observer.observe(section); });
    }

    window.addEventListener("resize", setup);
    document.addEventListener("htmx:afterSettle", setup);
    document.addEventListener("ledger:swapped", setup);
    document.addEventListener("DOMContentLoaded", setup);
    setup();
})();
