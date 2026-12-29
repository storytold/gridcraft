// GridCraft's Office.js bootstrap: the one hand-written script in GridCraft (docs/officejs.md).
//
// An add-in's page calls `Office.onReady(...)`, sets `Office.initialize` or calls
// `Office.actions.associate(...)` while it loads, but the library is wasm, which WebView2 won't
// compile synchronously at this size. So this script, which runs before the page's own:
//
// - keeps Microsoft's office.js from running: a <script> whose source is a known office.js URL
//   (parser-inserted or added later) gets an empty script instead;
// - defines `Office`, `Excel`, `OfficeExtension` and `OfficeRuntime` as properties nobody can
//   replace or delete: they answer stand-ins that hold early calls until the library (wasm)
//   hands over its objects, then the library's objects. A script that assigns its own `Office`
//   anyway has the assignment ignored (an `initialize` function on it is kept);
// - starts the library, then hands it what the page did meanwhile (`onReady` and `Excel.run`
//   calls, `Office.initialize`, `Office.actions.associate`);
// - answers `__craftOfficeInfo` (read only, for tests): whether `Office` is the library's,
//   which office.js script URLs got the empty script, and what went wrong in the page (uncaught
//   errors and rejections, console errors and warnings, scripts that loaded or failed, the
//   document's state, the library's `onReady` bookkeeping).
//
// The desktop app puts this, then wasm-bindgen's generated glue, then a call to
// `__craftOfficeStart(wasm_bindgen, <the wasm, base64>)` before the page's own scripts.
(function () {
  "use strict";
  var g = globalThis;
  if (g.__craftOfficeStart) return;
  function hidden(name, value) {
    Object.defineProperty(g, name, { value: value, writable: false, configurable: false, enumerable: false });
  }

  // ---------------------------------------------------------------- what went wrong (tests)

  var problems = [];
  var scripts = [];
  function note(kind, text) {
    if (problems.length < 100) problems.push(kind + ": " + String(text).slice(0, 1000));
  }
  function describe(a) {
    if (a && a.stack) return String(a.stack);
    if (a && typeof a === "object") { try { return JSON.stringify(a); } catch (e) { return String(a); } }
    return String(a);
  }
  if (typeof g.addEventListener === "function") {
    g.addEventListener("error", function (e) {
      var t = e && e.target;
      if (t && t !== g && t.tagName) {
        note("failed to load", t.tagName + " " + (t.src || t.href || ""));
      } else {
        note("uncaught", (e && e.error ? describe(e.error) : e && e.message) + " (" + (e && e.filename) + ":" + (e && e.lineno) + ")");
      }
    }, true);
    g.addEventListener("unhandledrejection", function (e) { note("unhandled rejection", describe(e && e.reason)); });
  }
  if (typeof document === "object" && typeof document.addEventListener === "function") {
    // `load` and `error` don't bubble, but they can be caught on the way down.
    var track = function (state) {
      return function (e) {
        var t = e && e.target;
        if (t && t.tagName === "SCRIPT" && scripts.length < 100) scripts.push({ src: String(t.src || "(inline)").slice(0, 500), state: state });
      };
    };
    document.addEventListener("load", track("loaded"), true);
    document.addEventListener("error", track("failed"), true);
  }
  if (g.console) {
    ["error", "warn"].forEach(function (m) {
      var original = g.console[m];
      if (typeof original !== "function") return;
      g.console[m] = function () {
        try { note("console." + m, Array.prototype.map.call(arguments, describe).join(" ")); } catch (e) { /* never break the page */ }
        return original.apply(this, arguments);
      };
    });
  }

  // ---------------------------------------------------------------- Microsoft's office.js

  // Microsoft's CDNs (any script there) and npm copies of @microsoft/office-js.
  var CDN = /^https?:\/\/(appsforoffice\.microsoft\.com|officeapis\.public\.onecdn\.static\.microsoft|[a-z0-9.-]+\.officeapps\.live\.com)\//i;
  var NPM = /\/@microsoft\/office-js(@[^\/]+)?\/.*\.js([?#].*)?$/i;
  var EMPTY = "data:text/javascript,%2F*%20GridCraft%3A%20Office.js%20is%20built%20in%20*%2F";
  var blocked = [];
  function isOfficeJs(url) {
    var u = String(url || "");
    try { u = new URL(u, g.document ? g.document.baseURI : undefined).href; } catch (e) { /* keep it as written */ }
    var hit = CDN.test(u) || NPM.test(u);
    if (hit && blocked.length < 50) blocked.push(u.slice(0, 500));
    return hit;
  }
  if (typeof document === "object" && typeof Element === "function" && typeof HTMLScriptElement === "function") {
    var setAttribute = Element.prototype.setAttribute;
    // A CSP that allows the CDN but not this data: replacement makes the script fire `error`
    // instead of `load`; a page's loader waiting for `load` must still continue.
    var neutralised = function (node) {
      if (!node || node.__craftNeutralised) return;
      node.__craftNeutralised = true;
      var onError = function (e) {
        if (e && e.target !== node) return;
        node.removeEventListener("error", onError, true);
        try {
          node.dispatchEvent(new Event("load"));
        } catch (err) { /* never break the page */ }
      };
      node.addEventListener("error", onError, true);
    };
    var neutralise = function (node) {
      if (node && node.tagName === "SCRIPT" && isOfficeJs(node.getAttribute("src"))) {
        neutralised(node);
        setAttribute.call(node, "src", EMPTY);
      }
    };
    // Scripts made by a page's code: `script.src = …` / `setAttribute("src", …)`.
    var src = Object.getOwnPropertyDescriptor(HTMLScriptElement.prototype, "src");
    if (src && src.set && src.configurable) {
      Object.defineProperty(HTMLScriptElement.prototype, "src", {
        get: src.get,
        set: function (v) {
          if (isOfficeJs(v)) {
            neutralised(this);
            src.set.call(this, EMPTY);
          } else {
            src.set.call(this, v);
          }
        },
        configurable: true,
        enumerable: src.enumerable
      });
    }
    var setAttributeNS = Element.prototype.setAttributeNS;
    Element.prototype.setAttributeNS = function (ns, name, value) {
      var local = String(name).split(":").pop().toLowerCase();
      if (this instanceof HTMLScriptElement && local === "src" && isOfficeJs(value)) {
        neutralised(this);
        value = EMPTY;
      }
      return setAttributeNS.call(this, ns, name, value);
    };
    Element.prototype.setAttribute = function (name, value) {
      if (this instanceof HTMLScriptElement && String(name).toLowerCase() === "src" && isOfficeJs(value)) {
        neutralised(this);
        value = EMPTY;
      }
      return setAttribute.call(this, name, value);
    };
    // Scripts in the page's HTML: the parser inserts the element, and observers run before it
    // runs the script (at the end tag), so the source can still change.
    if (typeof MutationObserver === "function") {
      new MutationObserver(function (records) {
        records.forEach(function (r) {
          r.addedNodes.forEach(function (n) {
            neutralise(n);
            if (n.querySelectorAll) n.querySelectorAll("script[src]").forEach(neutralise);
          });
        });
      }).observe(document, { childList: true, subtree: true });
    }
  }

  // ---------------------------------------------------------------- the globals

  var waiting = [];
  var started = false;
  var startError = null;
  var associations = [];
  function failQueued(why) {
    started = true;
    var queued = waiting.splice(0);
    queued.forEach(function (call) { call(why); });
  }
  function later(get) {
    return function () {
      var args = arguments;
      // A stand-in call after startup already failed rejects at once; before it, the call is
      // held for the library (or rejected with the failure, whichever comes first). Once the
      // library has been adopted, later calls go straight through to it.
      if (started) {
        if (startError) { return Promise.reject(new Error(startError)); }
        try { return Promise.resolve(get().apply(null, args)); } catch (e) { return Promise.reject(e); }
      }
      return new Promise(function (resolve, reject) {
        if (startError) { reject(new Error(startError)); return; }
        waiting.push(function (why) {
          if (why) { reject(new Error(why)); return; }
          try { resolve(get().apply(null, args)); } catch (e) { reject(e); }
        });
      });
    };
  }
  var standIn = {
    Office: {
      onReady: later(function () { return g.Office.onReady; }),
      actions: {
        associate: function (name, fn) {
          associations.push([name, fn]);
          // An early `Office` reference keeps this object; once the library is adopted, route
          // new registrations to the real actions object too.
          if (started && real.Office && real.Office.actions && real.Office.actions.associate) {
            try { real.Office.actions.associate(name, fn); } catch (e) { console.error(e); }
          }
        }
      }
    },
    Excel: { run: later(function () { return g.Excel.run; }) },
    OfficeExtension: {},
    OfficeRuntime: {}
  };
  var real = {};
  Object.keys(standIn).forEach(function (name) {
    Object.defineProperty(g, name, {
      get: function () { return real[name] || standIn[name]; },
      // Another Office.js (or a page's `var Office = …`): ignored, but its `initialize` counts.
      set: function (v) {
        var mine = real[name] || standIn[name];
        if (name === "Office" && v && v !== mine && typeof v.initialize === "function") {
          mine.initialize = v.initialize;
        }
      },
      configurable: false,
      enumerable: true
    });
  });
  // What tests check (office.eval): a copy each time, so a page can't change what's reported.
  Object.defineProperty(g, "__craftOfficeInfo", {
    get: function () {
      var state = null;
      try { state = g.__craftOfficeState ? JSON.parse(g.__craftOfficeState()) : null; } catch (e) { state = String(e); }
      return {
        bootstrap: true,
        library: !!real.Office,
        officeIsCraft: !!real.Office && g.Office === real.Office,
        blockedScripts: blocked.slice(),
        problems: problems.slice(),
        scripts: scripts.map(function (s) { return { src: s.src, state: s.state }; }),
        readyState: typeof document === "object" ? document.readyState : null,
        libraryState: state,
        startError: startError
      };
    },
    configurable: false,
    enumerable: false
  });
  // The library hands over its objects here, once each.
  hidden("__craftOfficeAdopt", function (name, value) {
    if (Object.prototype.hasOwnProperty.call(standIn, name) && !real[name]) real[name] = value;
    // A page may have captured the stand-in before startup. Copy the adopted properties onto
    // it so later reads through the old reference (for example `office.context`) see the real
    // library object; the functions that queued calls stay as they are.
    if (standIn[name] && value && typeof value === "object") {
      var target = standIn[name];
      var earlyInitialize = name === "Office" ? target.initialize : undefined;
      Object.keys(value).forEach(function (key) {
        // `initialize` stays a forwarding accessor: a page that captured this object before
        // startup must reach the library's setter when it assigns `office.initialize` later.
        if (name === "Office" && key === "initialize") return;
        try { target[key] = value[key]; } catch (e) { console.error(e); }
      });
      if (name === "Office") {
        try {
          Object.defineProperty(target, "initialize", {
            configurable: true,
            enumerable: true,
            get: function () { return value.initialize; },
            set: function (v) { value.initialize = v; }
          });
        } catch (e) { console.error(e); }
      }
      // A page may have assigned `Office.initialize` before startup; the adopted object's
      // accessor is initially undefined and must not erase that callback.
      if (typeof earlyInitialize === "function") target.initialize = earlyInitialize;
    }
  });

  // The library posts its requests here; the desktop web view's channel is `window.ipc`.
  if (!g.__craftOffice && g.ipc && g.ipc.postMessage) {
    var mac = /Mac/.test(navigator.platform || "");
    var ipc = g.ipc;
    hidden("__craftOffice", Object.freeze({ post: function (s) { ipc.postMessage(s); }, platform: mac ? "Mac" : "PC" }));
  }
  hidden("__craftOfficeStart", function (bindgen, wasmBase64) {
    var bytes = Uint8Array.from(atob(wasmBase64), function (c) { return c.charCodeAt(0); });
    bindgen({ module_or_path: bytes }).then(function () {
      // The library's start function has handed over its objects by now.
      var office = real.Office;
      if (!office) throw new Error("the library didn't define Office");
      if (typeof standIn.Office.initialize === "function") office.initialize = standIn.Office.initialize;
      associations.splice(0).forEach(function (a) {
        try { office.actions.associate(a[0], a[1]); } catch (e) { console.error(e); }
      });
      started = true;
      waiting.splice(0).forEach(function (call) { call(); });
    }).catch(function (e) {
      startError = describe(e);
      failQueued(startError);
      console.error("GridCraft Office.js failed to start", e);
    });
  });
})();
