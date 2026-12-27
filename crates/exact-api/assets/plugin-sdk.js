/*
 * Exact viewer plugin SDK, version 1. Built into every plugin frame as the global `exact`; the same file can be fetched from
 * /plugin-sdk/v1.js and typed with /plugin-sdk/v1.d.ts.
 *
 * The frame has no network and no access to Exact: everything a plugin gets, it gets from the viewer through the calls below
 * (postMessage underneath), and only what the manifest asked for and the user allowed.
 */
(function () {
  "use strict";
  var listeners = {};
  var pending = {};
  var nextId = 1;
  var ctx = null;
  var readyCbs = [];
  var parentWin = window.parent;

  function send(msg) {
    msg.__exact = 1;
    parentWin.postMessage(msg, "*");
  }
  function call(method, params) {
    return new Promise(function (resolve, reject) {
      var id = nextId++;
      pending[id] = { resolve: resolve, reject: reject };
      send({ t: "call", id: id, method: method, params: params || {} });
    });
  }
  function emit(name, data) {
    (listeners[name] || []).slice().forEach(function (f) {
      try {
        f(data);
      } catch (e) {
        console.error("exact plugin: handler of '" + name + "' failed", e);
      }
    });
  }
  function on(name, cb) {
    (listeners[name] = listeners[name] || []).push(cb);
    return function () {
      listeners[name] = (listeners[name] || []).filter(function (f) { return f !== cb; });
    };
  }

  // ---------------------------------------------------------------------------------------------------- look and feel
  var BASE_CSS =
    "html{color-scheme:dark;background:transparent}" +
    "*{box-sizing:border-box}" +
    "body{margin:0;padding:10px;font:13px/1.45 var(--font,system-ui,-apple-system,'Segoe UI',sans-serif);color:var(--text,#e0e0ea);background:transparent;-webkit-font-smoothing:antialiased}" +
    ".muted{color:var(--muted,rgba(255,255,255,.46))}.small{font-size:12px}" +
    ".btn{font:inherit;color:var(--text);background:var(--glass,rgba(255,255,255,.04));border:1px solid var(--border,rgba(255,255,255,.09));border-radius:8px;padding:5px 11px;cursor:pointer}" +
    ".btn:hover{background:var(--glass-h,rgba(255,255,255,.07));border-color:var(--border-h,rgba(170,15,234,.45))}" +
    ".btn.on,.btn.primary{background:var(--purple-d,rgba(170,15,234,.18));border-color:var(--border-h)}" +
    ".card{background:var(--glass);border:1px solid var(--border);border-radius:var(--radius,12px);padding:10px 12px;margin-bottom:8px}" +
    ".card h3{margin:0 0 6px;font-size:12px;font-weight:600;letter-spacing:.04em;text-transform:uppercase;color:var(--muted)}" +
    ".kv{display:grid;grid-template-columns:auto 1fr;gap:3px 12px;margin:0}.kv dt{color:var(--muted)}.kv dd{margin:0;word-break:break-word}" +
    ".stat{display:flex;flex-direction:column}.stat b{font-size:22px;font-weight:600;line-height:1.2}.stat span{color:var(--muted);font-size:12px}" +
    "table.t{border-collapse:collapse;width:100%}.t th,.t td{text-align:left;padding:3px 8px;border-bottom:1px solid var(--border)}.t th{color:var(--muted);font-weight:500;position:sticky;top:0;background:var(--bg,#0f0f14)}" +
    ".t tr.cur td{background:var(--purple-d)}" +
    ".row{display:flex;gap:8px;align-items:center;flex-wrap:wrap}.spacer{flex:1}" +
    ".msg{padding:8px 10px;border-radius:8px;border:1px solid var(--border);background:var(--glass)}.msg.error{border-color:var(--danger,#ff6b81);color:var(--danger,#ff6b81)}" +
    "canvas{display:block;max-width:100%}";

  function applyTheme(t) {
    var css = ":root{";
    Object.keys(t || {}).forEach(function (k) {
      if (/^--[a-z-]+$/.test(k)) css += k + ":" + String(t[k]).replace(/[;{}<>]/g, "") + ";";
    });
    css += "}";
    var el = document.getElementById("exact-theme");
    if (!el) {
      el = document.createElement("style");
      el.id = "exact-theme";
      document.head.appendChild(el);
    }
    el.textContent = css + BASE_CSS;
  }

  // ---------------------------------------------------------------------------------------------------- tiny DOM helpers
  function el(tag, attrs) {
    var node = document.createElement(tag);
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        var v = attrs[k];
        if (v == null || v === false) return;
        if (k === "class") node.className = v;
        else if (k === "style" && typeof v === "object") Object.assign(node.style, v);
        else if (k.slice(0, 2) === "on" && typeof v === "function") node.addEventListener(k.slice(2), v);
        else if (k === "text") node.textContent = v;
        else node.setAttribute(k, v === true ? "" : String(v));
      });
    }
    for (var i = 2; i < arguments.length; i++) append(node, arguments[i]);
    return node;
  }
  function append(node, c) {
    if (c == null || c === false) return;
    if (Array.isArray(c)) c.forEach(function (x) { append(node, x); });
    else node.appendChild(typeof c === "object" ? c : document.createTextNode(String(c)));
  }
  var ui = {
    el: el,
    mount: function (node) {
      document.body.replaceChildren(node);
    },
    card: function (title, body) {
      return el("div", { class: "card" }, title ? el("h3", { text: title }) : null, body);
    },
    button: function (label, onclick, opts) {
      return el("button", { class: "btn" + (opts && opts.primary ? " primary" : "") + (opts && opts.on ? " on" : ""), type: "button", onclick: onclick, title: opts && opts.title }, label);
    },
    keyValue: function (obj) {
      var dl = el("dl", { class: "kv" });
      Object.keys(obj).forEach(function (k) {
        dl.appendChild(el("dt", { text: k }));
        dl.appendChild(el("dd", { text: obj[k] == null || obj[k] === "" ? "–" : String(obj[k]) }));
      });
      return dl;
    },
    stat: function (value, label) {
      return el("div", { class: "stat" }, el("b", { text: String(value) }), el("span", { text: label }));
    },
    message: function (text, kind) {
      return el("div", { class: "msg" + (kind === "error" ? " error" : ""), role: kind === "error" ? "alert" : "status", text: text });
    },
    /** rows: array of objects; columns: names (default: the keys of the first row); highlight(row) -> bool marks a row */
    table: function (rows, columns, highlight) {
      columns = columns || (rows[0] ? Object.keys(rows[0]) : []);
      var t = el("table", { class: "t" }, el("thead", null, el("tr", null, columns.map(function (c) { return el("th", { text: c }); }))));
      var tb = el("tbody");
      rows.forEach(function (r) {
        tb.appendChild(el("tr", { class: highlight && highlight(r) ? "cur" : "" }, columns.map(function (c) { return el("td", { text: r[c] == null ? "" : String(r[c]) }); })));
      });
      t.appendChild(tb);
      return t;
    },
    /** a line of values with the position `at` marked: returns an element with an update(values, at) method */
    sparkline: function (values, at, opts) {
      opts = opts || {};
      var c = el("canvas", { width: opts.width || 300, height: opts.height || 60 });
      c.update = function (vs, pos) {
        var g = c.getContext("2d"), w = c.width, h = c.height, p = 4;
        g.clearRect(0, 0, w, h);
        var nums = vs.filter(isFinite);
        if (nums.length < 2) return;
        var lo = Math.min.apply(null, nums), hi = Math.max.apply(null, nums);
        if (hi === lo) hi = lo + 1;
        var x = function (i) { return p + (i / (vs.length - 1)) * (w - 2 * p); };
        var y = function (v) { return h - p - ((v - lo) / (hi - lo)) * (h - 2 * p); };
        g.strokeStyle = getComputedStyle(document.documentElement).getPropertyValue("--muted") || "#888";
        g.lineWidth = 1.5;
        g.beginPath();
        vs.forEach(function (v, i) { if (isFinite(v)) (i ? g.lineTo : g.moveTo).call(g, x(i), y(v)); });
        g.stroke();
        if (pos != null && pos >= 0 && pos < vs.length && isFinite(vs[pos])) {
          g.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--purple") || "#aa0fea";
          g.beginPath();
          g.arc(x(pos), y(vs[pos]), 4, 0, 7);
          g.fill();
        }
      };
      c.update(values, at);
      return c;
    },
  };

  // ---------------------------------------------------------------------------------------------------- tables
  function parseCsv(text) {
    var rows = [], row = [], cell = "", q = false, i = 0, n = text.length;
    // the delimiter: whichever of , ; tab | is most common in the first line
    var first = text.split(/\r?\n/, 1)[0] || "";
    var delim = [",", ";", "\t", "|"].map(function (d) { return [d, first.split(d).length]; }).sort(function (a, b) { return b[1] - a[1]; })[0][0];
    for (; i < n; i++) {
      var ch = text[i];
      if (q) {
        if (ch === '"') { if (text[i + 1] === '"') { cell += '"'; i++; } else q = false; }
        else cell += ch;
      } else if (ch === '"') q = true;
      else if (ch === delim) { row.push(cell); cell = ""; }
      else if (ch === "\n" || ch === "\r") {
        if (ch === "\r" && text[i + 1] === "\n") i++;
        row.push(cell); cell = ""; rows.push(row); row = [];
      } else cell += ch;
    }
    if (cell !== "" || row.length) { row.push(cell); rows.push(row); }
    return rows.filter(function (r) { return r.length > 1 || (r[0] || "").trim() !== ""; });
  }
  function Table(meta, csv) {
    var grid = parseCsv(csv || "");
    var seen = {};
    this.id = meta.id;
    this.name = meta.name;
    /** column names: the first row of the table */
    this.columns = (grid[0] || []).map(function (c, i) {
      c = String(c).trim() || "column" + (i + 1);
      seen[c] = (seen[c] || 0) + 1;
      return seen[c] > 1 ? c + "_" + seen[c] : c;
    });
    var cols = this.columns;
    /** every following row as an object by column name (text; use number()/numbers() for values) */
    this.rows = grid.slice(1).map(function (r) {
      var o = {};
      cols.forEach(function (c, i) { o[c] = r[i] == null ? "" : r[i]; });
      return o;
    });
  }
  Table.prototype.has = function (col) { return this.columns.indexOf(col) >= 0; };
  Table.prototype.values = function (col) { return this.rows.map(function (r) { return r[col]; }); };
  Table.prototype.numbers = function (col) { return this.rows.map(function (r) { return num(r[col]); }); };
  Table.prototype.find = function (col, value) {
    return this.rows.find(function (r) { return String(r[col]).trim() === String(value).trim(); }) || null;
  };
  Table.prototype.findNumber = function (col, value) {
    return this.rows.find(function (r) { return num(r[col]) === value; }) || null;
  };
  /** a number from a cell: accepts 1,5 as 1.5; NaN when it is not one */
  function num(v) {
    if (typeof v === "number") return v;
    var s = String(v == null ? "" : v).trim().replace(",", ".");
    return s === "" ? NaN : Number(s);
  }
  var tables = {
    /** the tables of the image set of the open image: [{id, name, rows, cols}] (needs the permission tables.read) */
    list: function () { return call("tables.list"); },
    /** one table by its name or id */
    get: function (nameOrId) {
      return call("tables.get", { table: nameOrId }).then(function (r) { return new Table(r, r.csv); });
    },
  };

  // ---------------------------------------------------------------------------------------------------- settings
  var settings = {
    get: function (key) { return ctx && ctx.settings ? ctx.settings[key] : undefined; },
    all: function () { return Object.assign({}, ctx && ctx.settings); },
    /** called with all settings when the user changes them in the settings dialog */
    onChange: function (cb) { return on("settings", cb); },
    /** keep a value of one's own (a declared setting) for this user */
    set: function (key, value) { return call("settings.set", { key: key, value: value }); },
  };

  // ---------------------------------------------------------------------------------------------------- 3D (small canvas renderer)
  function v3(a, b, f) { return [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]; }
  function sub(a, b) { return v3(a, b, function (x, y) { return x - y; }); }
  function add(a, b) { return v3(a, b, function (x, y) { return x + y; }); }
  function scl(a, k) { return [a[0] * k, a[1] * k, a[2] * k]; }
  function dot(a, b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }
  function cross(a, b) { return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]; }
  function len(a) { return Math.sqrt(dot(a, a)); }
  function unit(a) { var l = len(a) || 1; return scl(a, 1 / l); }
  function perp(a) { var u = Math.abs(a[0]) < 0.9 ? [1, 0, 0] : [0, 1, 0]; return unit(cross(a, u)); }

  /**
   * A scene on a canvas with a camera that turns with the pointer (drag) and zooms (wheel). Shapes are drawn back to front.
   *   var s = new exact.gfx.Scene3D(canvas); s.axes(1); s.arrow([0,0,0],[1,0.5,0],{color:"#aa0fea"}); s.render();
   * Coordinates: x to the right, y up, z towards the viewer (when yaw = pitch = 0).
   */
  function Scene3D(canvas, opts) {
    opts = opts || {};
    var self = this;
    this.canvas = canvas;
    this.shapes = [];
    this.yaw = opts.yaw != null ? opts.yaw : 0.7;
    this.pitch = opts.pitch != null ? opts.pitch : 0.45;
    this.zoom = opts.zoom || 1;
    var drag = null;
    canvas.style.touchAction = "none";
    canvas.addEventListener("pointerdown", function (e) { drag = [e.clientX, e.clientY]; canvas.setPointerCapture(e.pointerId); });
    canvas.addEventListener("pointermove", function (e) {
      if (!drag) return;
      self.yaw += (e.clientX - drag[0]) * 0.01;
      self.pitch = Math.max(-1.5, Math.min(1.5, self.pitch + (e.clientY - drag[1]) * 0.01));
      drag = [e.clientX, e.clientY];
      self.render();
    });
    canvas.addEventListener("pointerup", function () { drag = null; });
    canvas.addEventListener("wheel", function (e) { e.preventDefault(); self.zoom = Math.max(0.2, Math.min(8, self.zoom * (e.deltaY < 0 ? 1.1 : 0.9))); self.render(); }, { passive: false });
  }
  Scene3D.prototype.clear = function () { this.shapes = []; return this; };
  Scene3D.prototype.line = function (a, b, o) { this.shapes.push({ k: "line", a: a, b: b, o: o || {} }); return this; };
  Scene3D.prototype.axes = function (size) {
    var s = size || 1;
    this.line([0, 0, 0], [s, 0, 0], { color: "#ff6b81", width: 1.5, label: "x" });
    this.line([0, 0, 0], [0, s, 0], { color: "#5ad17a", width: 1.5, label: "y" });
    this.line([0, 0, 0], [0, 0, s], { color: "#5aa7ff", width: 1.5, label: "z" });
    return this;
  };
  /** a shaft with a cone for a head, shaded; o: {color, radius, headLength, headRadius} */
  Scene3D.prototype.arrow = function (from, to, o) {
    o = o || {};
    var d = sub(to, from), L = len(d);
    if (L < 1e-9) return this;
    var dir = unit(d);
    var headLen = Math.min(o.headLength != null ? o.headLength : L * 0.28, L * 0.6);
    var r = o.radius != null ? o.radius : L * 0.05;
    var hr = o.headRadius != null ? o.headRadius : r * 2.6;
    var base = sub(to, scl(dir, headLen));
    var u = perp(dir), w = cross(dir, u), N = 14, i, a0, a1;
    var ring = function (c, rad, k) { var t = k / N * Math.PI * 2; return add(c, add(scl(u, Math.cos(t) * rad), scl(w, Math.sin(t) * rad))); };
    for (i = 0; i < N; i++) {
      var q = [ring(from, r, i), ring(from, r, i + 1), ring(base, r, i + 1), ring(base, r, i)];
      this.shapes.push({ k: "poly", pts: q, color: o.color || "#aa0fea" });
      this.shapes.push({ k: "poly", pts: [ring(base, hr, i), ring(base, hr, i + 1), to], color: o.color || "#aa0fea" });
      this.shapes.push({ k: "poly", pts: [base, ring(base, hr, i + 1), ring(base, hr, i)], color: o.color || "#aa0fea" });
    }
    return this;
  };
  Scene3D.prototype.render = function () {
    var c = this.canvas, g = c.getContext("2d"), W = c.width, H = c.height;
    g.clearRect(0, 0, W, H);
    var cy = Math.cos(this.yaw), sy = Math.sin(this.yaw), cp = Math.cos(this.pitch), sp = Math.sin(this.pitch);
    var scale = Math.min(W, H) * 0.4 * this.zoom;
    // rotate: yaw around y, then pitch around x; the camera looks along -z
    var rot = function (p) {
      var x = p[0] * cy + p[2] * sy, z = -p[0] * sy + p[2] * cy, y = p[1];
      return [x, y * cp - z * sp, y * sp + z * cp];
    };
    var proj = function (r) { var f = 3 / (3 - r[2] * 0.5); return [W / 2 + r[0] * scale * f, H / 2 - r[1] * scale * f]; };
    var items = this.shapes.map(function (s) {
      if (s.k === "line") { var a = rot(s.a), b = rot(s.b); return { s: s, a: a, b: b, z: (a[2] + b[2]) / 2 }; }
      var pts = s.pts.map(rot);
      return { s: s, pts: pts, z: pts.reduce(function (m, p) { return m + p[2]; }, 0) / pts.length };
    }).sort(function (x, y) { return x.z - y.z; });
    var light = unit([0.4, 0.8, 0.9]);
    items.forEach(function (it) {
      if (it.s.k === "line") {
        var p = proj(it.a), q = proj(it.b);
        g.strokeStyle = it.s.o.color || "#888"; g.lineWidth = it.s.o.width || 1;
        g.beginPath(); g.moveTo(p[0], p[1]); g.lineTo(q[0], q[1]); g.stroke();
        if (it.s.o.label) { g.fillStyle = it.s.o.color || "#888"; g.font = "11px system-ui"; g.fillText(it.s.o.label, q[0] + 4, q[1] - 4); }
        return;
      }
      var n = unit(cross(sub(it.pts[1], it.pts[0]), sub(it.pts[2], it.pts[0])));
      var shade = 0.45 + 0.55 * Math.abs(dot(n, light));
      var col = it.s.color, m = /^#([0-9a-f]{6})$/i.exec(col);
      var rgb = m ? [0, 2, 4].map(function (k) { return parseInt(m[1].substr(k, 2), 16); }) : [170, 15, 234];
      g.fillStyle = "rgb(" + rgb.map(function (v) { return Math.round(v * shade); }).join(",") + ")";
      g.beginPath();
      it.pts.forEach(function (pt, i) { var pp = proj(pt); (i ? g.lineTo : g.moveTo).call(g, pp[0], pp[1]); });
      g.closePath(); g.fill();
    });
    return this;
  };

  // ---------------------------------------------------------------------------------------------------- the global
  var exact = {
    version: 1,
    /** resolves with the context once the viewer has answered: {surface, image, frame, settings, permissions, plugin} */
    connect: function () {
      if (ctx) return Promise.resolve(ctx);
      return new Promise(function (res) { readyCbs.push(res); });
    },
    on: on,
    get image() { return ctx && ctx.image; },
    get frame() { return ctx && ctx.frame; },
    get surface() { return ctx && ctx.surface; },
    tables: tables,
    settings: settings,
    ui: ui,
    gfx: { Scene3D: Scene3D },
    num: num,
    parseCsv: parseCsv,
    /** go to a frame (0-based; needs the permission viewer.control) */
    seek: function (frame) { return call("viewer.seek", { frame: frame }); },
    /** a short message in the viewer */
    notify: function (text) { return call("notify", { text: String(text) }); },
    /** opens the settings dialog of the viewer for this plugin */
    openSettings: function () { return call("settings.open"); },
    /** asks the viewer to give this surface another height (px) */
    resize: function (height) { send({ t: "resize", height: Math.round(height) }); },
  };
  Object.defineProperty(window, "exact", { value: exact, writable: false });

  window.addEventListener("message", function (e) {
    if (e.source !== parentWin) return;
    var m = e.data;
    if (!m || m.__exact !== 1) return;
    if (m.t === "init") {
      ctx = m.ctx;
      applyTheme(ctx.theme);
      var cbs = readyCbs; readyCbs = [];
      cbs.forEach(function (f) { f(ctx); });
      emit("ready", ctx);
    } else if (m.t === "result") {
      var p = pending[m.id];
      if (!p) return;
      delete pending[m.id];
      if (m.ok) p.resolve(m.value);
      else p.reject(new Error(m.error || "failed"));
    } else if (m.t === "event") {
      if (m.name === "settings") ctx.settings = m.data;
      if (m.name === "frame") ctx.frame = m.data;
      if (m.name === "image") ctx.image = m.data;
      if (m.name === "theme") applyTheme(m.data);
      emit(m.name, m.data);
    }
  });
  window.addEventListener("error", function (e) { send({ t: "error", message: String(e.message || e).slice(0, 300) }); });
  window.addEventListener("unhandledrejection", function (e) { send({ t: "error", message: String((e.reason && e.reason.message) || e.reason).slice(0, 300) }); });
  applyTheme({});
  send({ t: "hello", surface: document.body.getAttribute("data-surface") || "" });
})();
