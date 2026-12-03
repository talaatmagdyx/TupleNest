/* ============================================================================
   TupleNest site — shared behaviour
   Nav (solid-on-scroll, mobile menu), live GitHub stars, direct downloads for
   the visitor's computer, copy buttons, FAQ accordion, scroll reveal, footer year.
   No third-party scripts, no analytics — the site ships nothing the app won't.
   ========================================================================== */
(function () {
  "use strict";
  var REPO = "talaatmagdyx/TupleNest";

  /* ---- sticky nav: transparent over hero, solid after scroll ---- */
  var nav = document.querySelector("header.nav");
  function onScroll() {
    if (!nav) return;
    if (window.scrollY > 12) nav.classList.add("solid");
    else nav.classList.remove("solid");
  }
  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  /* ---- mobile menu ---- */
  var toggle = document.querySelector(".menu-toggle");
  var menu = document.querySelector(".mobile-menu");
  if (toggle && menu) {
    toggle.setAttribute("aria-expanded", "false");
    toggle.addEventListener("click", function () {
      var open = menu.classList.toggle("open");
      toggle.setAttribute("aria-expanded", open ? "true" : "false");
    });
    menu.addEventListener("click", function (e) {
      if (e.target.tagName === "A") {
        menu.classList.remove("open");
        toggle.setAttribute("aria-expanded", "false");
      }
    });
  }

  /* ---- live GitHub star count (graceful: hidden if the call fails) ---- */
  var starEls = document.querySelectorAll("[data-stars]");
  if (starEls.length) {
    fetch("https://api.github.com/repos/" + REPO, { headers: { Accept: "application/vnd.github+json" } })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (d) {
        if (!d || typeof d.stargazers_count !== "number") return;
        var n = d.stargazers_count;
        var txt = n >= 1000 ? (n / 1000).toFixed(1).replace(/\.0$/, "") + "k" : String(n);
        starEls.forEach(function (el) {
          el.textContent = "★ " + txt;
          el.classList.remove("hidden");
        });
      })
      .catch(function () {});
  }

  /* ---- downloads: detect the computer, link straight to its file ---- */
  // Asset names carry the version, so the links come from the latest release.
  // Without the API (offline, rate-limited) the download page keeps its static
  // links and other pages' buttons go to the download page.
  var SUFFIX = { "macOS arm": "_aarch64.dmg", "macOS x86": "_x64.dmg", "Windows x86": "_x64-setup.exe" };
  function detectOS() {
    var p = ((navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "").toLowerCase();
    var ua = (navigator.userAgent || "").toLowerCase();
    if (/iphone|ipad|android/.test(ua) || navigator.maxTouchPoints > 1 && p.indexOf("mac") > -1) return null;
    if (p.indexOf("mac") > -1 || ua.indexOf("mac os") > -1) return "macOS";
    if (p.indexOf("win") > -1 || ua.indexOf("windows") > -1) return "Windows";
    if (p.indexOf("linux") > -1 || ua.indexOf("linux") > -1) return "Linux";
    return null;
  }
  // ponytail: only Chromium reports the CPU; Safari and Firefox get Apple Silicon, the common case.
  function detectArch() {
    var d = navigator.userAgentData;
    if (!d || !d.getHighEntropyValues) return Promise.resolve("arm");
    return d.getHighEntropyValues(["architecture"]).then(function (v) { return v.architecture === "x86" ? "x86" : "arm"; }, function () { return "arm"; });
  }
  var os = detectOS();

  /* ---- install guides: one system at a time, the visitor's first ---- */
  // Without this script all three guides show side by side.
  var gtabs = document.querySelector(".gtabs");
  if (gtabs) {
    var tabs = [].slice.call(gtabs.querySelectorAll("[role=tab]"));
    var guides = document.querySelector(".guides");
    var show = function (name, focus) {
      tabs.forEach(function (t) {
        var on = t.getAttribute("data-os") === name;
        t.setAttribute("aria-selected", on ? "true" : "false");
        t.tabIndex = on ? 0 : -1;
        if (on && focus) t.focus();
      });
      guides.querySelectorAll(".guide").forEach(function (g) { g.hidden = g.getAttribute("data-os") !== name; });
    };
    tabs.forEach(function (t, i) {
      t.addEventListener("click", function () { show(t.getAttribute("data-os")); });
      t.addEventListener("keydown", function (e) {
        var d = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
        if (d) show(tabs[(i + d + tabs.length) % tabs.length].getAttribute("data-os"), true);
      });
    });
    guides.classList.add("tabbed");
    gtabs.hidden = false;
    show(os || "macOS");
  }
  var assets = null; // suffix -> {url, name, size}
  var latest = fetch("https://api.github.com/repos/" + REPO + "/releases/latest", { headers: { Accept: "application/vnd.github+json" } })
    .then(function (r) { return r.ok ? r.json() : null; })
    .then(function (rel) {
      if (!rel || !rel.assets) return;
      assets = {};
      document.querySelectorAll("[data-version]").forEach(function (el) { el.textContent = rel.tag_name; });
      document.querySelectorAll("[data-asset]").forEach(function (a) {
        var suf = a.getAttribute("data-asset");
        var hit = rel.assets.filter(function (x) { return x.name.slice(-suf.length) === suf; })[0];
        if (!hit) return;
        assets[suf] = hit;
        a.href = hit.browser_download_url;
        var row = a.closest(".dlrow");
        if (!row) return;
        var n = row.querySelector("[data-name]"), z = row.querySelector("[data-size]");
        if (n) n.textContent = hit.name;
        if (z) z.textContent = Math.max(1, Math.round(hit.size / 1048576)) + " MB";
      });
      rel.assets.forEach(function (x) {
        Object.keys(SUFFIX).forEach(function (k) { var suf = SUFFIX[k]; if (!assets[suf] && x.name.slice(-suf.length) === suf) assets[suf] = x; });
      });
    })
    .catch(function () {});

  detectArch().then(function (arch) {
    var key = os + " " + (os === "macOS" ? arch : "x86");
    var label = !os ? "All downloads" : os === "macOS" ? (arch === "arm" ? "macOS · Apple Silicon" : "macOS · Intel") : os;
    document.querySelectorAll("[data-detected]").forEach(function (el) { el.textContent = os ? label : "not detected"; });
    var block = os && document.querySelector('.dlos[data-os="' + os + '"]');
    if (block) {
      block.classList.add("mine");
      var row = os === "macOS" ? block.querySelector('.dlrow[data-arch="' + arch + '"]') : block.querySelector(".dlrow");
      if (row) row.classList.add("mine");
    }
    var buttons = document.querySelectorAll("[data-download]");
    buttons.forEach(function (el) {
      el.textContent = os ? "Download for " + os : "All downloads";
      if (!SUFFIX[key]) el.setAttribute("href", "download.html#" + (os ? os.toLowerCase() : "platforms"));
    });
    if (!SUFFIX[key]) return;
    latest.then(function () {
      var hit = assets && assets[SUFFIX[key]];
      buttons.forEach(function (el) { el.setAttribute("href", hit ? hit.browser_download_url : el.getAttribute("href") || "download.html#platforms"); });
    });
  });

  /* ---- copy buttons ---- */
  document.querySelectorAll("[data-copy]").forEach(function (b) {
    b.addEventListener("click", function () {
      if (!navigator.clipboard) return;
      navigator.clipboard.writeText(b.getAttribute("data-copy")).then(function () {
        b.textContent = "Copied";
        setTimeout(function () { b.textContent = "Copy"; }, 1500);
      });
    });
  });

  /* ---- FAQ accordion ---- */
  document.querySelectorAll(".qa button").forEach(function (btn) {
    btn.setAttribute("aria-expanded", "false");
    btn.addEventListener("click", function () {
      var open = btn.parentElement.classList.toggle("open");
      btn.setAttribute("aria-expanded", open ? "true" : "false");
    });
  });

  /* ---- scroll reveal ---- */
  var reveals = document.querySelectorAll(".reveal");
  if ("IntersectionObserver" in window && reveals.length) {
    var io = new IntersectionObserver(function (entries) {
      entries.forEach(function (e) {
        if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); }
      });
    }, { threshold: 0.12 });
    reveals.forEach(function (el) { io.observe(el); });
  } else {
    reveals.forEach(function (el) { el.classList.add("in"); });
  }

  /* ---- footer year ---- */
  var y = document.querySelector("[data-year]");
  if (y) y.textContent = new Date().getFullYear();
})();
