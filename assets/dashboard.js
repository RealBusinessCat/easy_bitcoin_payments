function pwHelper(inputId, btnId, countId) {
  var pw = document.getElementById(inputId), b = document.getElementById(btnId), c = document.getElementById(countId);
  function upd() {
    var n = pw.value.length;
    c.textContent = n >= 16 ? n + " characters. Long enough." : n + " of 16 characters";
  }
  pw.addEventListener("input", upd);
  b.addEventListener("click", function () {
    var show = pw.type === "password";
    pw.type = show ? "text" : "password";
    b.textContent = show ? "Hide" : "Show";
  });
  upd();
}
pwHelper("pw-new", "pw-new-show", "pw-new-count");
(function () {
"use strict";
var csrf = "";
var twofaOn = false, twofaDeclined = false, paused = false, passkeysOn = false, loginPasskey = null;
var $ = function (id) { return document.getElementById(id); };
var views = ["login", "home", "orders", "inv", "alerts", "hooks", "set"];

function el(tag, text, cls) { var e = document.createElement(tag); if (text !== undefined) e.textContent = text; if (cls) e.className = cls; return e; }
function clear(n) { while (n.firstChild) n.removeChild(n.firstChild); }
// A status as a pill: symbol + word (the symbol is decoration; the word carries it).
var ST = {
  paid: ["\u2713", "Paid", "st-ok"], overpaid: ["\u2713", "Paid (extra)", "st-ok"], underpaid: ["\u25d0", "Part paid", "st-warn"],
  pending: ["\u25cb", "Open", ""], expired: ["\u2013", "Expired", ""], cancelled: ["\u00d7", "Cancelled", ""]
};
function pill(status, label) {
  var d = ST[status] || ["", String(status), ""], s = el("span", "", "st " + d[2]);
  var i = el("span", d[0]); i.setAttribute("aria-hidden", "true"); s.appendChild(i);
  s.appendChild(document.createTextNode(label || d[1])); return s;
}
// A list row: amount (bold) over a muted second line, pill on the right.
function prow(amount, sub, status, label) {
  var r = el("div", "", "prow"), l = el("span", "", "pl");
  l.appendChild(el("span", amount, "pa")); if (sub) l.appendChild(el("span", sub, "pd"));
  r.appendChild(l); r.appendChild(pill(status, label)); return r;
}
function row(a, b, cls) { var r = el("div", "", "row"); r.appendChild(el("span", a)); r.appendChild(el("span", b, cls || "")); return r; }
// Where the guides live (rendered on GitHub). One map, so every reference is a real link.
var DOCS_BASE = "https://github.com/reya01/easy_bitcoin_payments/blob/main/docs/";
var DOCS = {
  forgot: DOCS_BASE + "IF_SOMETHING_LOOKS_WRONG.md#2-you-think-someone-saw-your-recovery-words-or-your-admin-password",
  wrong: DOCS_BASE + "IF_SOMETHING_LOOKS_WRONG.md",
  known: DOCS_BASE + "KNOWN_ISSUES.md"
};
function docLink(key, text) { var a = el("a", text); a.href = DOCS[key]; a.target = "_blank"; a.rel = "noopener noreferrer"; return a; }
document.querySelectorAll("[data-doc]").forEach(function (a) { a.href = DOCS[a.getAttribute("data-doc")]; });
$("forgot-link").href = DOCS.forgot;
// Messages are announced to screen readers: problems as alerts, the rest as status.
// "Known issues in the docs" becomes a real link.
function say(id, text, bad) {
  var m = $(id); m.textContent = "";
  text = String(text); var phrase = "Known issues in the docs", i = text.indexOf(phrase);
  if (i >= 0) {
    m.appendChild(document.createTextNode(text.slice(0, i)));
    m.appendChild(docLink("known", phrase));
    m.appendChild(document.createTextNode(text.slice(i + phrase.length)));
  } else { m.textContent = text; }
  m.className = "msg " + (bad ? "bad" : "ok");
  m.setAttribute("role", bad ? "alert" : "status");
}
// One in-page confirmation for every action that cannot be undone. (The browser's own
// confirm() box is blocked in some in-app browsers, which made guarded buttons do nothing.)
// Resolves true only when the confirm button is pressed.
function askConfirm(o) {
  return new Promise(function (resolve) {
    var before = document.activeElement;
    var back = el("div", "", ""); back.id = "dlg-back";
    var dlg = el("div", "", "dlg"); dlg.setAttribute("role", "alertdialog"); dlg.setAttribute("aria-modal", "true");
    dlg.setAttribute("aria-labelledby", "dlg-title"); dlg.setAttribute("aria-describedby", "dlg-body");
    var h = el("h2", o.title); h.id = "dlg-title";
    var b = el("p", o.body); b.id = "dlg-body";
    var btns = el("div", "", "btns");
    var no = el("button", o.cancel || "Cancel"); no.type = "button";
    var yes = el("button", o.ok || "Confirm", o.danger === false ? "primary" : "danger"); yes.type = "button";
    btns.appendChild(no); btns.appendChild(yes);
    dlg.appendChild(h); dlg.appendChild(b); dlg.appendChild(btns); back.appendChild(dlg);
    function done(v) {
      document.removeEventListener("keydown", key, true);
      if (back.parentNode) back.parentNode.removeChild(back);
      try { if (before && before.focus) before.focus(); } catch (e) {}
      resolve(v);
    }
    function key(e) {
      if (e.key === "Escape") { e.preventDefault(); done(false); }
      else if (e.key === "Tab") {
        // keep focus inside the box
        var first = no, last = yes;
        if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
        else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
      }
    }
    no.addEventListener("click", function () { done(false); });
    yes.addEventListener("click", function () { done(true); });
    back.addEventListener("click", function (e) { if (e.target === back) done(false); });
    document.addEventListener("keydown", key, true);
    document.body.appendChild(back);
    no.focus();
  });
}
// A card that could not load says so, with a way to try again, instead of staying silent.
function retryCard(box, text, again) {
  clear(box); box.classList.remove("hidden");
  box.appendChild(el("p", text, "bad"));
  var b = el("button", "Try again", "small"); b.type = "button";
  b.addEventListener("click", function () { b.disabled = true; again(); });
  box.appendChild(b);
}
function when(s) { if (!s) return ""; var d = new Date(s); return isNaN(d) ? s : d.toLocaleString(); }

// Long lists show one short page at a time, newest first, with Newer / Older
// buttons. Each list asks for one row more than a page so it knows whether an
// older page exists.
var PAGE = { orders: 0, deliveries: 0, audit: 0, sweeps: 0, upkeep: 0 };
var PAGE_SIZE = { orders: 15, deliveries: 15, audit: 15, sweeps: 5, upkeep: 5 };
function pageQuery(key) { return "limit=" + (PAGE_SIZE[key] + 1) + "&offset=" + (PAGE[key] * PAGE_SIZE[key]); }
// True (after asking again for page 1) when the page we were on no longer exists.
function pageGone(key, count, reload) {
  if (count === 0 && PAGE[key] > 0) { PAGE[key] = 0; reload(); return true; }
  return false;
}
// Draws the Newer / Older bar under a list (nothing when one page is all there is).
function pagerFor(box, key, count, reload) {
  var more = count > PAGE_SIZE[key];
  if (PAGE[key] === 0 && !more) return false;
  var bar = el("div", "", "pager"); bar.style.cssText = "display:flex;justify-content:space-between;align-items:center;margin-top:12px";
  var newer = el("button", "\u2190 Newer", "small"); newer.type = "button"; newer.disabled = PAGE[key] === 0;
  newer.addEventListener("click", function () { PAGE[key] = Math.max(0, PAGE[key] - 1); reload(); });
  var older = el("button", "Older \u2192", "small"); older.type = "button"; older.disabled = !more;
  older.addEventListener("click", function () { PAGE[key]++; reload(); });
  bar.appendChild(newer); bar.appendChild(el("span", "Page " + (PAGE[key] + 1), "muted")); bar.appendChild(older);
  box.appendChild(bar);
}

function api(method, path, body) {
  var spends = body !== undefined && body !== null && Object.prototype.hasOwnProperty.call(body, "code");
  return apiCall(method, path, body).then(function (j) { if (spends) resetPkInputs(); return j; }, function (e) { if (spends) resetPkInputs(); throw e; });
}
function apiCall(method, path, body) {
  var h = { "accept": "application/json" };
  if (body !== undefined) h["content-type"] = "application/json";
  if (method !== "GET") h["x-ebp-csrf"] = csrf;
  return fetch(path, { method: method, headers: h, credentials: "same-origin", body: body === undefined ? undefined : JSON.stringify(body) })
    .catch(function () { throw new Error("Can't reach your server right now. Check your internet connection and that the server is running, then try again."); })
    .then(function (r) {
      return r.text().then(function (t) {
        var j = null; try { j = t ? JSON.parse(t) : null; } catch (e) {}
        if (r.status === 401 && path.indexOf("/admin/login") !== 0) { signedOut(); throw new Error("Please sign in again."); }
        if (!r.ok) throw new Error((j && ((j.error && j.error.message) || j.message)) || (r.status === 429 ? "Too many wrong tries in a short time. Wait a few minutes, then try again." : r.status >= 500 ? "The server had a problem. Try again in a minute; if it keeps happening, see Known issues in the docs." : "The server did not accept that (error " + r.status + ")."));
        return j;
      });
    });
}

// Your checkout's look: a logo (PNG, JPEG or WebP, under 500 KB; larger ones are shrunk in the
// browser before upload, and the server still checks the file itself) and an accent colour, shown
// on both the payment page and your payment server screens. Design only.
var MAX_LOGO_BYTES = 500 * 1024;
var MAX_RAW_LOGO_BYTES = 15 * 1024 * 1024;
var MAX_LOGO_DIM = 512;
function shrinkLogo(f) {
  if (f.size <= MAX_LOGO_BYTES) return Promise.resolve(f);
  if (f.size > MAX_RAW_LOGO_BYTES) return Promise.reject(new Error("That picture is too big. Use a smaller picture."));
  if (f.type && f.type !== "image/png" && f.type !== "image/jpeg" && f.type !== "image/webp") {
    return Promise.reject(new Error("Use a PNG, JPEG or WebP picture."));
  }
  return new Promise(function (resolve, reject) {
    var fr = new FileReader();
    fr.onerror = function () { reject(new Error("Use a PNG, JPEG or WebP picture.")); };
    fr.onload = function () {
      var img = new Image();
      img.onload = function () {
        var w = img.naturalWidth || img.width;
        var h = img.naturalHeight || img.height;
        if (!w || !h) { reject(new Error("Use a PNG, JPEG or WebP picture.")); return; }
        var scale = Math.min(1, MAX_LOGO_DIM / Math.max(w, h));
        var tw = Math.max(1, Math.round(w * scale));
        var th = Math.max(1, Math.round(h * scale));
        var tries = f.type === "image/png"
          ? [["image/png", undefined, false], ["image/webp", 0.85, false], ["image/webp", 0.7, false], ["image/jpeg", 0.85, true], ["image/jpeg", 0.65, true]]
          : f.type === "image/webp"
            ? [["image/webp", 0.85, false], ["image/webp", 0.7, false], ["image/jpeg", 0.85, true], ["image/jpeg", 0.65, true]]
            : [["image/jpeg", 0.85, true], ["image/jpeg", 0.7, true], ["image/jpeg", 0.55, true]];
        var i = 0;
        function next() {
          if (i >= tries.length) { reject(new Error("That picture is too big. Use one under 500 KB.")); return; }
          var t = tries[i++];
          var c = document.createElement("canvas"); c.width = tw; c.height = th;
          var ctx = c.getContext("2d");
          if (!ctx) { reject(new Error("That picture is too big. Use one under 500 KB.")); return; }
          if (t[2]) { ctx.fillStyle = "#ffffff"; ctx.fillRect(0, 0, tw, th); }
          ctx.drawImage(img, 0, 0, tw, th);
          c.toBlob(function (blob) {
            if (blob && blob.size > 0 && blob.size <= MAX_LOGO_BYTES) resolve(blob);
            else next();
          }, t[0], t[1]);
        }
        next();
      };
      img.onerror = function () { reject(new Error("Use a PNG, JPEG or WebP picture.")); };
      img.src = fr.result;
    };
    fr.readAsDataURL(f);
  });
}
// Apply the shop's logo and button colour on the payment server's own screens too.
// Design only; invalid or external values leave the standard look.
function applyDashBrand(b) {
  try {
    var root = document.documentElement.style;
    var a = b && typeof b.accent === "string" && /^#[0-9a-f]{6}$/i.test(b.accent) ? b.accent : null;
    if (a) {
      var n = parseInt(a.slice(1), 16), r = (n >> 16) & 255, g = (n >> 8) & 255, bl = n & 255;
      var lum = (0.2126 * r + 0.7152 * g + 0.0722 * bl) / 255;
      root.setProperty("--accent", a);
      root.setProperty("--on-accent", lum < 0.55 ? "#ffffff" : "#1d1530");
    } else {
      root.removeProperty("--accent");
      root.removeProperty("--on-accent");
    }
    var dot = document.querySelector("header .dot");
    var existing = $("dash-logo");
    if (b && typeof b.logo === "string" && b.logo.indexOf("/brand/logo") === 0) {
      if (existing) {
        if (existing.getAttribute("src") !== b.logo) existing.src = b.logo;
      } else if (dot) {
        var img = document.createElement("img");
        img.className = "logo"; img.alt = ""; img.id = "dash-logo";
        img.onerror = function () { if (img.parentNode) img.parentNode.removeChild(img); if (dot) dot.classList.remove("hidden"); };
        img.src = b.logo;
        dot.classList.add("hidden");
        dot.parentNode.insertBefore(img, dot);
      }
    } else {
      if (existing && existing.parentNode) existing.parentNode.removeChild(existing);
      if (dot) dot.classList.remove("hidden");
    }
  } catch (e) { /* the standard look stays */ }
}
function loadBrand() {
  var box = $("brand-card"); if (!box) return;
  api("POST", "/admin/brand/status", {}).then(function (b) { renderBrand(b || {}); }).catch(function (e) {
    clear(box); box.appendChild(el("p", e.message, "bad"));
  });
}
function renderBrand(b) {
  applyDashBrand(b);
  var box = $("brand-card"); clear(box);
  var msg = el("p", "", "msg hidden"); msg.id = "brand-msg";
  function say(t, bad) { msg.textContent = t; msg.className = "msg " + (bad ? "bad" : "ok"); }
  box.appendChild(el("p", "Shown at the top of the payment page (next to your shop's name) and on your payment server pages. Leave it empty for the standard look.", "muted"));
  // Logo
  box.appendChild(el("h3", "Logo", ""));
  if (b.logo) {
    var pv = document.createElement("img"); pv.src = b.logo; pv.alt = "Your logo"; pv.id = "brand-logo-preview";
    pv.style.height = "48px"; pv.style.maxWidth = "200px"; pv.style.objectFit = "contain"; pv.style.display = "block"; pv.style.margin = "6px 0";
    box.appendChild(pv);
  }
  var file = document.createElement("input"); file.type = "file"; file.id = "brand-logo-file"; file.accept = "image/png,image/jpeg,image/webp";
  box.appendChild(file);
  box.appendChild(el("p", "A PNG, JPEG or WebP picture (larger ones are shrunk automatically, up to 500 KB). A wide logo on a clear background looks best.", "muted"));
  var row = el("div", "", "btns");
  var up = el("button", b.logo ? "Use this picture instead" : "Use this picture", "primary"); up.type = "button"; up.id = "brand-logo-save";
  up.addEventListener("click", function () {
    var f = file.files && file.files[0];
    if (!f) { say("Choose a picture first.", true); return; }
    up.disabled = true;
    if (f.size > MAX_LOGO_BYTES) say("Shrinking picture\u2026", false);
    shrinkLogo(f)
      .then(function (body) {
        return fetch("/admin/brand/logo", { method: "POST", credentials: "same-origin", headers: { "content-type": "application/octet-stream", "x-ebp-csrf": csrf }, body: body });
      })
      .then(function (r) {
        return r.text().then(function (t) {
          var j = null; try { j = JSON.parse(t); } catch (e) {}
          if (r.status === 401) { signedOut(); throw new Error("Please sign in again."); }
          if (r.status === 413) throw new Error("That picture is too big. Use one under 500 KB.");
          if (!r.ok) throw new Error((j && j.error && j.error.message) || "The picture was not saved. Try again.");
          return j;
        });
      })
      .then(function (j) { renderBrand(j || {}); say2("Saved. Your logo is on the payment page now."); })
      .catch(function (e) { up.disabled = false; say(e.message, true); });
  });
  row.appendChild(up);
  if (b.logo) {
    var rm = el("button", "Remove the logo", ""); rm.type = "button"; rm.id = "brand-logo-remove";
    rm.addEventListener("click", function () {
      api("POST", "/admin/brand/logo/remove", {}).then(function (j) { renderBrand(j || {}); say2("Removed. The payment page shows the standard look."); }).catch(function (e) { say(e.message, true); });
    });
    row.appendChild(rm);
  }
  box.appendChild(row);
  // Colour
  box.appendChild(el("h3", "Colour", ""));
  var col = document.createElement("input"); col.type = "color"; col.id = "brand-accent"; col.value = b.accent || "#ff8a00";
  box.appendChild(col);
  var cnote = el("p", "", "msg warn hidden"); cnote.id = "brand-contrast-note";
  box.appendChild(cnote);
  // Live checkout preview (updates as you drag the colour picker)
  var pvBox = el("div", "", "brand-pv"); pvBox.id = "brand-preview";
  var pvHead = el("div", "", "brand-pv-head");
  var pvDot = null;
  if (b.logo && b.logo.indexOf("/brand/logo") === 0) {
    var pvImg = document.createElement("img"); pvImg.src = b.logo; pvImg.alt = ""; pvImg.className = "brand-pv-logo";
    pvHead.appendChild(pvImg);
  } else {
    pvDot = el("span", "", "brand-pv-dot");
    pvHead.appendChild(pvDot);
  }
  pvHead.appendChild(el("span", b.store_name || "Your shop"));
  pvBox.appendChild(pvHead);
  pvBox.appendChild(el("div", "USD 10.00", "brand-pv-amt"));
  pvBox.appendChild(el("div", "about 15,000 sats", "muted"));
  var pvBtn = el("div", "Open in my wallet app", "brand-pv-btn"); pvBtn.id = "brand-preview-btn";
  pvBox.appendChild(pvBtn);
  box.appendChild(pvBox);
  function paintPreview(hex) {
    var a = /^#[0-9a-f]{6}$/i.test(hex) ? hex : "#ff8a00";
    var n = parseInt(a.slice(1), 16), r = (n >> 16) & 255, g = (n >> 8) & 255, bl = n & 255;
    var lum = (0.2126 * r + 0.7152 * g + 0.0722 * bl) / 255;
    var on = lum < 0.55 ? "#ffffff" : "#1d1530";
    pvBtn.style.background = a; pvBtn.style.color = on;
    if (pvDot) pvDot.style.background = a;
    if (lum > 0.88) {
      cnote.textContent = "This colour is very light and may look faint on white cards. A darker shade is easier to see.";
      cnote.classList.remove("hidden");
    } else {
      cnote.classList.add("hidden");
    }
  }
  paintPreview(col.value);
  col.addEventListener("input", function () { paintPreview(col.value); });
  var row2 = el("div", "", "btns");
  var sv = el("button", "Save this colour", "primary"); sv.type = "button"; sv.id = "brand-accent-save";
  sv.addEventListener("click", function () {
    api("POST", "/admin/brand/accent", { accent: col.value }).then(function (j) { renderBrand(j || {}); say2("Saved. Buttons on the payment page use your colour now."); }).catch(function (e) { say(e.message, true); });
  });
  row2.appendChild(sv);
  if (b.accent) {
    var rs = el("button", "Back to the standard orange", ""); rs.type = "button"; rs.id = "brand-accent-reset";
    rs.addEventListener("click", function () {
      api("POST", "/admin/brand/accent", { accent: null }).then(function (j) { renderBrand(j || {}); say2("Back to the standard orange."); }).catch(function (e) { say(e.message, true); });
    });
    row2.appendChild(rs);
  }
  box.appendChild(row2);
  box.appendChild(msg);
  function say2(t) { var m = $("brand-msg"); if (m) { m.textContent = t; m.className = "msg ok"; } }
}

// Settings sections start folded; open the one a link or button is sending the owner to.
function openFold(id) {
  try { var e = $(id); var d = e && e.closest("details.fold"); if (d) d.open = true; } catch (x) {}
}
// Leaving Settings folds every section again, so coming back always starts tidy.
function foldSettings() {
  document.querySelectorAll("#v-set details").forEach(function (d) { d.open = false; });
  exFoldOpened = false;
}
function show(name) {
  if (name !== "set") foldSettings();
  if (name !== "alerts") phoneStepsWanted = false;
  views.forEach(function (v) { $("v-" + v).classList.toggle("hidden", v !== name); });
  var tabs = document.querySelectorAll("#tabs button");
  for (var i = 0; i < tabs.length; i++) tabs[i].classList.toggle("on", tabs[i].getAttribute("data-v") === name);
  if (name === "home") { PAGE.sweeps = 0; PAGE.upkeep = 0; loadHome(); cheerCheck(); }
  if (name === "orders") { PAGE.orders = 0; loadOrders(); }
  if (name === "inv") { loadInvSettings(); loadInvList(); } else invStopWatch();
  if (name === "alerts") loadAlerts();
  if (name === "hooks") { PAGE.deliveries = 0; loadDeliveries(); loadKeylock(); }
  // The emergency answer is fetched ahead, so the section is usually ready when it is opened.
  if (name === "set") { PAGE.audit = 0; loadAudit(); loadPayout(); loadExit(); loadInvSettings(); loadAddress(); loadBrand(); } else odStopPoll();
  if (name === "home" || name === "set" || name === "alerts") loadPhone();
  if (name === "home" || name === "set") loadTwofa();
  if (name === "home") loadRecon();
}
function signedOut() { var n = $("login-note"); if (pwChanged) { n.textContent = "Password changed. Sign in with your new password."; n.classList.remove("hidden"); pwChanged = false; } else { n.classList.add("hidden"); } csrf = ""; twofaOn = false; twofaDeclined = false; paused = false; passkeysOn = false; loginPasskey = null; $("login-pk").classList.add("hidden"); $("code-box").classList.add("hidden"); $("code").value = ""; $("tabs").classList.add("hidden"); $("logout").classList.add("hidden"); show("login"); }
function signedIn(token) { csrf = token; loadInvSettings(); $("tabs").classList.remove("hidden"); $("logout").classList.remove("hidden"); $("base").textContent = location.origin; show(location.hash === "#test" ? "orders" : "home"); if (location.hash === "#test") { try { $("tp-sats").focus(); } catch (e) {} } }

function boot() {
  fetch("/admin/session", { credentials: "same-origin" }).then(function (r) { return r.json(); }).then(function (s) {
    if (s.authenticated) { twofaOn = !!s.twofa; twofaDeclined = !!s.twofa_declined; paused = !!s.paused; passkeysOn = !!s.passkeys; return signedIn(s.csrf); }
    $("nopw").classList.toggle("hidden", !!s.password_set);
    show("login");
  }).catch(function () { show("login"); });
}

$("login-form").addEventListener("submit", function (e) {
  e.preventDefault();
  $("login-err").classList.add("hidden");
  $("login-btn").disabled = true;
  var body = { password: $("pw").value };
  if (!$("code-box").classList.contains("hidden")) body.code = $("code").value;
  api("POST", "/admin/login", body).then(function (r) {
    if (r.code_required) {
      $("code-box").classList.remove("hidden"); $("code").focus();
      loginPasskey = r.passkey || null;
      $("login-pk").classList.toggle("hidden", !(loginPasskey && passkeysCanSignIn()));
      return;
    }
    $("pw").value = ""; $("code").value = ""; $("code-box").classList.add("hidden"); $("login-pk").classList.add("hidden"); loginPasskey = null; signedIn(r.csrf);
  })
    .catch(function (e) {
      var m = $("login-err");
      m.textContent = /code/i.test(e.message) ? e.message : "That password didn't work.";
      m.classList.remove("hidden");
    })
    .then(function () { $("login-btn").disabled = false; });
});
$("logout").addEventListener("click", function () { api("POST", "/admin/logout", {}).then(signedOut).catch(signedOut); });
document.querySelectorAll("#tabs button").forEach(function (b) { b.addEventListener("click", function () { show(b.getAttribute("data-v")); }); });
document.addEventListener("click", function (e) {
  var id = e.target && e.target.getAttribute && e.target.getAttribute("data-copy");
  if (id && navigator.clipboard) navigator.clipboard.writeText($(id).textContent).then(function () { e.target.textContent = "Copied"; });
});

// ---- Updates (Home tab: the Version row and the Update card) ----
// EBP never updates itself. With the update helper installed on the server
// (scripts/install-update-helper.sh), the owner can update from here: they
// decide twice (Start update, then Update now after seeing the signature result
// and both versions), and the second decision needs the admin password and, if
// two-step sign-in is on, a 6-digit code. Every check runs in the helper.
var UPD = { busy: false, waitId: "", target: "", timer: null, started: 0 };
var UPD_REASONS = {
  older: "This version is older than the one you run. EBP never goes backwards.",
  same_version: "You already run this version.",
  signature_failed: "The signature check failed: this image was not built and signed by this project's release workflow. Do not update, and tell the project.",
  digest_changed: "The release's image changed since you checked it. Press Start update to check it again.",
  commit_mismatch: "The release's files and its image come from different commits. Do not update, and tell the project.",
  no_commit: "The signature did not say which commit built the image, so the files could not be matched to it.",
  no_digest: "Could not download this release's image address from GitHub. Check that the server has internet, then try again later.",
  bad_digest: "The release's image address is not in the expected form, so it was not used.",
  no_cosign: "The signature checker could not be set up (it needs internet). Try again later, or update from the Console.",
  fetch_failed: "Could not reach GitHub to fetch the release files. Try again later.",
  no_tag: "This release's files are not on GitHub.",
  no_running_version: "The helper could not read which version runs now, so it refused (it never skips the check against going backwards). Try again in a minute.",
  arch: "The signed image is only built for x86-64 servers. Update from the Console: run cd /opt/ebp, then ./scripts/update.sh --from-source.",
  checkout_failed: "The EBP folder could not switch to the release's files (it may have local changes). Update from the Console to see why.",
  start_failed: "The new version did not start, so the old image setting was put back. In the Console run ./scripts/start.sh, then ask for help.",
  unexpected: "The update helper stopped before it finished. Try again in a minute."
};
function updReason(code) { return UPD_REASONS[code] || ("The update helper stopped (" + (code || "unknown reason") + ")."); }
function updLink(text, href) { var a = el("a", text); a.href = href; a.target = "_blank"; a.rel = "noopener noreferrer"; return a; }
function updStop() { if (UPD.timer) { clearTimeout(UPD.timer); UPD.timer = null; } }

function loadVersion() {
  api("GET", "/api/v1/admin/version").then(function (v) {
    renderVersionRow(v);
    if (!UPD.busy) renderUpdate(v);
  }).catch(function () { if (!UPD.busy) retryCard($("update"), "We couldn't check for updates.", loadVersion); });
}

function renderVersionRow(v) {
  var h = $("health");
  var r = el("div", "", "row"); r.id = "version-row";
  r.appendChild(el("span", "Version"));
  var right = el("span", v.current + (v.update_available && v.latest ? " · " : (v.check_enabled ? " · up to date" : "")));
  if (v.update_available && v.latest) {
    var a = el("a", "Update available"); a.href = "#update";
    a.addEventListener("click", function (e) { e.preventDefault(); $("update").scrollIntoView({ behavior: "smooth" }); });
    right.appendChild(a);
  }
  r.appendChild(right);
  var old = $("version-row"); if (old && old.parentNode) old.parentNode.removeChild(old);
  h.appendChild(r);
  var oldv = $("verify-line"); if (oldv && oldv.parentNode) oldv.parentNode.removeChild(oldv);
  var vl = verifyLine(v); if (vl) h.appendChild(vl);
}

// "Is this server running exactly its signed release?" The update helper (outside EBP) compares
// the image that is running with the one this project's release workflow signed for this
// version, and checks that signature. Only when the owner asks; it changes nothing.
var VER = { timer: null, until: 0, id: "" };
function verifyLine(v) {
  if (!v.helper_can_verify) return null;
  var st = v.verify_status && v.verify_status.version === v.current ? v.verify_status : null;
  var box = el("div", "", "check verify"); box.id = "verify-line";
  var btn = el("button", st ? "Check again" : "Check that this server runs the real release", "linkish"); btn.type = "button"; btn.id = "verify-start";
  btn.addEventListener("click", verifyStart);
  var fresh = st && st.state === "checking" && (Date.now() / 1000 - st.at) < 300;
  if (st && st.state === "checking" && !fresh && !VER.timer) st = { state: "failed", code: "unexpected", digest: "", at: st.at };
  if (VER.timer || fresh) {
    box.appendChild(el("div", "Checking that this server runs its signed release. This takes up to a minute.", "muted"));
    if (!VER.timer) verifyPoll();
    return box;
  }
  if (!st) { box.appendChild(btn); return box; }
  var short = st.digest ? " (image " + st.digest.slice(0, 15) + "\u2026" + st.digest.slice(-6) + ")" : "";
  if (st.state === "verified") {
    box.appendChild(el("div", "\u2713 Runs exactly the signed " + v.current + " release" + short, "ok"));
    box.appendChild(el("div", "Checked " + new Date(st.at * 1000).toLocaleString() + ". A signature shows who built it, not that it has no bugs.", "muted"));
  } else if (st.code === "running_mismatch") {
    box.appendChild(el("div", "\u2715 This server is NOT running the signed " + v.current + " release", "bad"));
    box.appendChild(el("div", "Something changed the program this server runs. Pause new payments (Settings, Pause payments), do not change any settings, and ask for help.", "muted"));
  } else if (st.code === "built_locally") {
    box.appendChild(el("div", "This server runs a copy built on this computer, so there is no signed release to compare it with.", "muted"));
  } else {
    box.appendChild(el("div", "! The check could not finish", "warn"));
    box.appendChild(el("div", st.code === "not_running" ? "The payment server was not running." : updReason(st.code), "muted"));
  }
  box.appendChild(btn);
  return box;
}
function verifyStart() {
  var b = $("verify-start"); if (b) b.disabled = true;
  api("POST", "/admin/update/verify", {}).then(function (r) {
    VER.id = (r && r.request_id) || ""; VER.until = Date.now() + 180000;
    verifyPoll();
    loadVersion();
  }).catch(function (e) {
    var l = $("verify-line"); if (b) b.disabled = false;
    if (l) { var m = el("div", e.message, "bad"); l.appendChild(m); }
  });
}
function verifyPoll() {
  if (VER.timer) clearTimeout(VER.timer);
  VER.timer = setTimeout(function () {
    VER.timer = null;
    api("GET", "/api/v1/admin/version").then(function (v) {
      var st = v.verify_status;
      var waiting = Date.now() < VER.until && (!st || st.state === "checking" || (VER.id && st.request_id && st.request_id !== VER.id));
      if (waiting) { VER.timer = setTimeout(function () { VER.timer = null; verifyPoll(); }, 0); }
      renderVersionRow(v);
    }).catch(function () { /* try again on the next look at Home */ });
  }, 3000);
}

function renderUpdate(v) {
  var u = $("update"); clear(u);
  var st = v.helper_status || null;
  // Just updated: say so once (for a day), with the result.
  if (st && st.state === "done" && st.version === v.current && (Date.now() / 1000 - st.at) < 86400) {
    u.classList.remove("hidden");
    u.appendChild(el("strong", "Updated to version " + v.current, "ok"));
    u.appendChild(el("p", "The update finished. Check above that the wallet is connected before you take payments again.", "muted"));
    if (!v.update_available) return;
    clear(u);
  }
  if (st && st.state === "failed") {
    u.classList.remove("hidden");
    u.appendChild(el("strong", "The last update did not finish", "bad"));
    u.appendChild(el("p", updReason(st.code)));
    if (!v.update_available) return;
  }
  if (!v.update_available || !v.latest) { if (!u.firstChild) u.classList.add("hidden"); return; }
  u.classList.remove("hidden");
  var L = v.latest;
  u.appendChild(el("strong", (L.security ? "Security update available: " : "Update available: ") + "version " + L.version, L.security ? "bad" : ""));
  u.appendChild(el("p", "You run " + v.current + ". Your server never updates itself; you choose when. " + (v.open_orders > 0 ? "You have " + v.open_orders + " open order(s); it is best to wait until they finish. " : "No open orders right now, so this is a good moment. ") + "Your data is backed up automatically before an update.", "muted"));
  if (/^https:\/\/github\.com\//.test(L.url)) u.appendChild(updLink("What changed in this version", L.url));
  if (v.host === "render") {
    u.appendChild(el("p", "To update: open your Render dashboard, choose this service, then Manual Deploy → Deploy latest commit.", "muted"));
    return;
  }
  if (!v.helper_version) {
    u.appendChild(el("p", "The one-tap update is not set up on this server. Open the option below to set it up or to update from the Console.", "muted"));
    u.appendChild(updFallback(L, true));
    return;
  }
  // A finished check for this exact version: show the comparison and the second decision.
  if (st && st.state === "ready" && st.code === "ok" && st.version === L.version && st.running === v.current && st.digest) {
    renderConfirm(v, st);
    return;
  }
  if (st && st.state === "refused" && st.version === L.version) {
    u.appendChild(el("p", "The last check was refused: " + updReason(st.code) + " Nothing was changed.", "bad"));
  }
  var btns = el("div", "", "btns");
  btns.appendChild(button("Start update", function (b) { startCheck(v, b); }, "primary"));
  u.appendChild(btns);
  u.appendChild(el("p", "Start update only checks the new version first (about a minute). Nothing changes until you confirm on the next screen.", "muted"));
  u.appendChild(updFallback(L, false));
}

// The Console commands, folded away: only for when the update from this page did not work.
function updFallback(L, needHelper) {
  var d = document.createElement("details");
  d.className = "updfold";
  d.appendChild(el("summary", "Did the automatic update fail? Tap here"));
  d.appendChild(el("p", "This is the backup way, for when the update button did not work or is not there.", "muted"));
  if (needHelper) {
    d.appendChild(el("p", "Install the update helper once, so this page can update the server from now on. Open your server's Console (at your hosting company), log in as root, and run these two lines, one at a time (/opt/ebp is where the server was set up; if you chose another folder, go there instead):", "muted"));
    d.appendChild(el("div", "cd /opt/ebp", "secret"));
    d.appendChild(el("div", "./scripts/install-update-helper.sh", "secret"));
    d.appendChild(el("p", "When it says the helper is installed, refresh this admin page to see the change: the Update card will then show a Start update button.", "muted"));
  }
  d.appendChild(el("p", "To update from the Console instead, run these three lines, one at a time. The second only checks the new version's signature; the third asks you to type yes before anything changes (/opt/ebp is where the server was set up; if you chose another folder, go there instead):", "muted"));
  d.appendChild(el("div", "cd /opt/ebp", "secret"));
  d.appendChild(el("div", "./scripts/update.sh --check " + L.version, "secret"));
  d.appendChild(el("div", "./scripts/update.sh " + L.version, "secret"));
  d.appendChild(el("p", "Afterwards, refresh this admin page to see the new version.", "muted"));
  return d;
}

// First decision: ask the helper to check, then wait for its answer.
function startCheck(v, b) {
  b.disabled = true;
  var u = $("update");
  api("POST", "/admin/update/check", { version: v.latest.version }).then(function (r) {
    UPD.busy = true; UPD.waitId = r.request_id; UPD.target = v.latest.version; UPD.started = Date.now();
    clear(u);
    u.appendChild(el("strong", "Checking version " + v.latest.version));
    u.appendChild(el("p", "The helper is checking the new version's signature with GitHub and Sigstore. This takes about a minute. Nothing changes yet.", "muted"));
    u.appendChild(button("Cancel", function () { updStop(); UPD.busy = false; loadVersion(); }, "small"));
    pollCheck();
  }).catch(function (e) { b.disabled = false; u.appendChild(el("p", e.message, "bad")); });
}
function pollCheck() {
  updStop();
  UPD.timer = setTimeout(function () {
    api("GET", "/api/v1/admin/version").then(function (v) {
      var st = v.helper_status;
      if (st && st.request_id === UPD.waitId && st.state !== "checking") { UPD.busy = false; renderVersionRow(v); renderUpdate(v); return; }
      if (Date.now() - UPD.started > 4 * 60 * 1000) {
        UPD.busy = false; var u = $("update"); clear(u);
        u.appendChild(el("strong", "The update helper did not answer", "bad"));
        u.appendChild(el("p", "It may not be running. In your server's Console run: systemctl status ebp-update-helper.path. Nothing was changed.", "muted"));
        u.appendChild(button("Try again", function () { loadVersion(); }, "small"));
        return;
      }
      pollCheck();
    }).catch(function () { pollCheck(); });
  }, 3000);
}

// The comparison and the second decision.
function renderConfirm(v, st) {
  var u = $("update"); clear(u); u.classList.remove("hidden");
  u.appendChild(el("strong", "Ready to update: please check, then confirm"));
  var cmp = el("div", "", "upd-compare");
  var now = el("div"); now.appendChild(el("span", "Now", "muted")); now.appendChild(el("strong", st.running || v.current));
  var neu = el("div"); neu.appendChild(el("span", "New", "muted")); neu.appendChild(el("strong", st.version));
  cmp.appendChild(now); cmp.appendChild(el("span", "→", "muted")); cmp.appendChild(neu);
  u.appendChild(cmp);
  u.appendChild(el("p", "✓ Signature OK: built and signed by this project's release workflow for v" + st.version + (st.commit ? ", from commit " + st.commit.slice(0, 12) : "") + ".", "ok"));
  u.appendChild(el("p", "Image (digest):", "muted"));
  u.appendChild(el("div", st.digest, "secret"));
  var repo = v.repo_url || "https://github.com/reya01/easy_bitcoin_payments";
  var links = el("p", "Inspect it further on GitHub: ", "muted");
  links.appendChild(updLink("the release page", (v.latest && /^https:\/\/github\.com\//.test(v.latest.url)) ? v.latest.url : repo + "/releases/tag/v" + st.version));
  links.appendChild(document.createTextNode(" (compare the digest and read the notes), and "));
  links.appendChild(st.run_url ? updLink("the workflow run that built and signed it", st.run_url) : updLink("the commit and its checks", repo + "/commit/" + st.commit));
  links.appendChild(document.createTextNode("."));
  u.appendChild(links);
  // Two promises the owner must make before the password box even matters. The server
  // refuses the update without both, so this is not only a reminder on the page.
  var pre = el("div", "", "warnbox");
  pre.appendChild(el("strong", "Before you update: two quick checks"));
  pre.appendChild(el("p", "An update restarts your server. If anything ever went wrong, a fresh backup and your 12 recovery words are what let you carry on.", "muted"));
  pre.appendChild(el("p", "1. Download a fresh backup", "ack-h"));
  var steps = el("ol", "", "ack-steps");
  var s1 = el("li", "Tap "); var ba = el("a", "Go to Download a backup"); ba.href = "#";
  ba.addEventListener("click", function (e) { e.preventDefault(); show("set"); openFold("fold-backup"); });
  s1.appendChild(ba); s1.appendChild(document.createTextNode(" (it opens in Settings)."));
  steps.appendChild(s1);
  steps.appendChild(el("li", "Type your admin password and tap Download encrypted backup."));
  steps.appendChild(el("li", "Save the file somewhere that is not this server: your phone's files, your computer, or cloud storage."));
  steps.appendChild(el("li", "Come back to Home. If it has been more than 30 minutes, tap Start update again."));
  pre.appendChild(steps);
  var l1 = el("label", "", "ack"); var c1 = document.createElement("input"); c1.type = "checkbox"; c1.id = "upd-ack-backup";
  l1.appendChild(c1); l1.appendChild(el("span", "I downloaded a fresh backup and saved it somewhere safe, outside this server."));
  pre.appendChild(l1);
  pre.appendChild(el("p", "2. Check your 12 recovery words", "ack-h"));
  pre.appendChild(el("p", "This server never stores or shows your 12 recovery words, so it cannot check them for you. They are the only way to get your money back if this server is lost. Find them now: the paper or the password manager where you saved them.", "muted"));
  var l2 = el("label", "", "ack"); var c2 = document.createElement("input"); c2.type = "checkbox"; c2.id = "upd-ack-seed";
  l2.appendChild(c2); l2.appendChild(el("span", "I still have my 12 recovery words saved somewhere safe, and I can find them."));
  pre.appendChild(l2);
  u.appendChild(pre);
  u.appendChild(field("upd-pw", "Your admin password", "password"));
  var cw = el("div"); cw.className = "needcode" + (twofaOn ? "" : " hidden");
  cw.appendChild(field("upd-code", "Code from your authenticator app", "tel", "6 digits"));
  u.appendChild(cw);
  var msg = el("p", "", "bad hidden");
  var btns = el("div", "", "btns");
  var both = function () { return c1.checked && c2.checked; };
  var go = button("Update now", function (b) {
    if (!both()) return;
    b.disabled = true; msg.classList.add("hidden");
    var body = { version: st.version, digest: st.digest, password: $("upd-pw").value, backup_ack: c1.checked, seed_ack: c2.checked };
    if (twofaOn) body.code = $("upd-code").value.trim();
    api("POST", "/admin/update/apply", body).then(function () {
      UPD.busy = true; UPD.target = st.version; UPD.started = Date.now();
      renderUpdating();
    }).catch(function (e) { b.disabled = !both(); msg.textContent = e.message; msg.classList.remove("hidden"); });
  }, "primary");
  go.disabled = true;
  var hint = el("p", "Tick both boxes above to turn on Update now.", "muted");
  var sync = function () { go.disabled = !both(); hint.classList.toggle("hidden", both()); };
  c1.addEventListener("change", sync); c2.addEventListener("change", sync);
  btns.appendChild(go);
  btns.appendChild(button("Cancel", function () { clear(u); u.classList.add("hidden"); }, "small"));
  u.appendChild(btns); u.appendChild(hint); u.appendChild(msg);
}

// Second decision made: the helper checks once more, then switches. EBP restarts.
function renderUpdating() {
  var u = $("update"); clear(u);
  u.appendChild(el("strong", "Updating to version " + UPD.target));
  u.appendChild(el("p", "The helper checks the release once more, then switches the server. The page reconnects by itself in about a minute; keep it open.", "muted"));
  pollApply();
}
function pollApply() {
  updStop();
  UPD.timer = setTimeout(function () {
    fetch("/api/v1/admin/version", { credentials: "same-origin", headers: { accept: "application/json" } })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (v) {
        var st = v && v.helper_status;
        if (v && v.current === UPD.target) {
          updStop(); UPD.busy = false;
          var u = $("update"); clear(u);
          u.appendChild(el("strong", "Updated to version " + UPD.target, "ok"));
          u.appendChild(el("p", "Done. This page now reloads to show the new version. If it asks you to sign in, sign in again.", "muted"));
          setTimeout(function () { location.reload(); }, 3000);
          return;
        }
        if (st && (st.state === "refused" || st.state === "failed") && st.version === UPD.target) {
          updStop(); UPD.busy = false;
          var u2 = $("update"); clear(u2);
          u2.appendChild(el("strong", st.state === "refused" ? "Update refused" : "The update did not finish", "bad"));
          u2.appendChild(el("p", updReason(st.code) + (st.state === "refused" ? " Nothing was changed." : "")));
          u2.appendChild(button("Back", function () { loadVersion(); }, "small"));
          return;
        }
        if (Date.now() - UPD.started > 6 * 60 * 1000) {
          updStop(); UPD.busy = false;
          var u3 = $("update"); clear(u3);
          u3.appendChild(el("strong", "This is taking longer than expected", "bad"));
          u3.appendChild(el("p", "Reload this page in a minute. If Home does not show the new version, in your server's Console look at: cat updates/status/last-run.log", "muted"));
          return;
        }
        pollApply();
      })
      .catch(function () { pollApply(); });
  }, 3000);
}

// ---- Weekly check against your own wallet ----
// Dollars per bitcoin, from the server (null = unknown or turned off). Used where an amount is
// judged in dollars (the "is this a large invoice?" question), not for showing money.
var USD = null;
// The owner's own currency for showing money next to sats: {code, rate} from the server, or null
// when its price is unknown (then only sats are shown). Display only; chosen in Settings.
var FIAT = null;
// The server's whole answer about it ({code, source, per_btc, choices}), for Settings.
var DISPLAY = null;
var CUR_NAMES = { USD: "US dollar", EUR: "Euro", GBP: "British pound", CHF: "Swiss franc", CAD: "Canadian dollar", AUD: "Australian dollar", JPY: "Japanese yen" };
// Settings, "Your currency": which money Home shows next to sats. Display only: what customers
// pay, how orders are priced and the bookkeeping files do not change.
var CUR_SAVED = null;
function renderCurrency(msg) {
  var box = $("cur-card"); if (!box) return;
  // Home redraws this after a save: keep the "Saved" line for a few seconds.
  if (msg) CUR_SAVED = { text: msg, until: Date.now() + 8000 };
  else if (CUR_SAVED && Date.now() < CUR_SAVED.until) msg = CUR_SAVED.text;
  clear(box);
  var d = DISPLAY;
  if (!d || !d.choices) { box.appendChild(el("p", "This server is too old to choose a currency. Update it from Home first.", "muted")); return; }
  var name = function (c) { return (CUR_NAMES[c] || c) + " (" + c + ")"; };
  if ($("cur-sub")) $("cur-sub").textContent = "Showing " + name(d.code) + " next to sats.";
  var auto = d.source === "shop" ? "Automatic: " + name(d.code) + ", the currency your shop's orders are priced in"
    : d.source === "default" ? "Automatic: US dollar until your shop has orders in a currency" : "Automatic (your shop's currency)";
  box.appendChild(el("p", "Pick the money shown next to sats on Home, in invoices and in messages here. It only changes what you see: what customers pay, how your orders are priced and your bookkeeping files stay the same."));
  var lab = el("label", "Show amounts in"); lab.htmlFor = "cur-select";
  var sel = document.createElement("select"); sel.id = "cur-select";
  var o = document.createElement("option"); o.value = ""; o.textContent = auto; sel.appendChild(o);
  d.choices.forEach(function (c) { var x = document.createElement("option"); x.value = c; x.textContent = name(c); sel.appendChild(x); });
  sel.value = d.source === "chosen" ? d.code : "";
  box.appendChild(lab); box.appendChild(sel);
  var note = el("p", "", "msg" + (msg ? " ok" : " hidden")); note.id = "cur-msg"; if (msg) note.textContent = msg;
  if (!(d.per_btc > 0)) { note.className = "msg warn"; note.textContent = "There is no recent bitcoin price for " + d.code + " right now, so only sats are shown until there is."; }
  box.appendChild(note);
  sel.addEventListener("change", function () {
    sel.disabled = true;
    api("POST", "/admin/display-currency", { currency: sel.value || null }).then(function (j) {
      DISPLAY = j; FIAT = j && j.per_btc > 0 ? { code: j.code, rate: Number(j.per_btc) } : null;
      renderCurrency("Saved. Amounts now show in " + name(j.code) + ".");
      loadHome();
    }).catch(function (e) { sel.disabled = false; var m = $("cur-msg"); if (m) { m.textContent = e.message; m.className = "msg bad"; } });
  });
}
// "€0.38" for an amount in sats, in the owner's currency at the given (or Home's) price; "" when
// no price is known. Below the smallest coin it says "<€0.01" ("<¥1" for yen).
function fiatOf(n, code, rate) {
  code = code || (FIAT && FIAT.code); rate = rate || (FIAT && FIAT.rate);
  n = Math.abs(Number(n));
  if (!code || !(rate > 0) || !isFinite(n)) return "";
  var f;
  try { f = new Intl.NumberFormat("en-US", { style: "currency", currency: code }); } catch (e) { return ""; }
  var dp = f.resolvedOptions().maximumFractionDigits, v = n / 1e8 * rate, least = Math.pow(10, -dp);
  return v > 0 && v < least ? "<" + f.format(least) : f.format(v);
}
// "1,000 sats ($0.40)". Same wording rules as the checkout page and the server's messages.
function fmtSats(n) {
  n = Number(n);
  var out = n.toLocaleString("en-US") + " sats", txt = fiatOf(n);
  return txt ? out + " (" + txt + ")" : out;
}
function loadRecon() {
  api("POST", "/admin/reconcile/status", {}).then(function (r) {
    var box = $("recon"); clear(box);
    if (!r.paid_orders && !r.swept_sats) { box.classList.add("hidden"); return; }
    box.classList.remove("hidden");
    // Checked within the last week: fold it away to one line so it does not take
    // up room on the Home page. It opens out again on a tap, and by itself when due.
    var host = box;
    if (r.due) {
      box.appendChild(el("strong", "Time for your weekly wallet check", "bad"));
    } else {
      host = document.createElement("details");
      host.style.margin = "0";
      host.appendChild(el("summary", r.last_checked_at
        ? "Weekly wallet check: done " + when(r.last_checked_at * 1000) + ". Tap to check again."
        : "Weekly wallet check: your first one is due " + (r.next_due_at ? "on " + new Date(r.next_due_at * 1000).toLocaleDateString(undefined, { month: "long", day: "numeric" }) : "in about a week") + ". Tap to check now."));
      box.appendChild(host);
    }
    var days = r.days + " days";
    if (r.swept_sats > 0) {
      host.appendChild(el("p", "Open your own wallet. Does it show about " + fmtSats(r.swept_sats) + " received from this server in the last " + days + "?"));
    } else {
      host.appendChild(el("p", "This server says it has not sent anything on to your wallet in the last " + days + ". Open your own wallet and check that nothing arrived from it either."));
    }
    host.appendChild(el("p", "This is the one check that does not depend on this server telling the truth. Payments are sent on in batches, so the amount in your wallet can lag a little behind your orders.", "muted"));
    host.appendChild(el("p", "For reference: in the last " + days + " this server marked " + r.paid_orders + " order" + (r.paid_orders === 1 ? "" : "s") + " paid (" + fmtSats(r.paid_sats) + ").", "muted"));
    if (r.last_checked_at) host.appendChild(el("p", "Last checked " + when(r.last_checked_at * 1000) + ".", "muted"));
    var btns = el("div", "", "btns");
    var ok = el("button", "I checked: it matches"); ok.type = "button"; ok.className = r.due ? "primary" : "";
    ok.addEventListener("click", function () { ok.disabled = true; api("POST", "/admin/reconcile/done", {}).then(loadRecon).catch(function () { ok.disabled = false; }); });
    btns.appendChild(ok);
    host.appendChild(btns);
    var d = document.createElement("details");
    d.appendChild(el("summary", "It doesn't match"));
    d.appendChild(el("p", "1. In Settings, press \"Pause new payments\". Then in your shop, turn off the Bitcoin payment method (WooCommerce: Settings, Payments, Bitcoin, untick Enable).", "muted"));
    d.appendChild(el("p", "2. Do not delete anything on the server; it may help work out what happened.", "muted"));
    var p3 = el("p", "3. Turn the server off at your hosting company, then follow ", "muted");
    p3.appendChild(docLink("wrong", "\"If something looks wrong\""));
    p3.appendChild(document.createTextNode(" before you do anything else. Never type your recovery words anywhere while fixing this."));
    d.appendChild(p3);
    host.appendChild(d);
  }).catch(function () { retryCard($("recon"), "We couldn't check your backup.", loadRecon); });
}

// ---- Phone alerts (optional, via the free ntfy app) ----
function phoneBtn(label, fn, plain) {
  var b = el("button", label); b.type = "button"; if (plain) b.className = "plain";
  b.addEventListener("click", function () { b.disabled = true; fn(b); });
  return b;
}
function phoneAct(path, body, done) {
  api("POST", path, body || {}).then(function (r) { done(null, r); }).catch(function (e) { done(e); });
}
// A folded row like the ones in Settings: a title and one sentence, closed until it is pressed.
function phoneFold(id, title, sentence) {
  var d = document.createElement("details"); d.className = "fold"; d.id = id;
  var sm = document.createElement("summary"), fx = el("span", "", "fx");
  fx.appendChild(el("span", title, "ft")); fx.appendChild(el("span", sentence, "fs"));
  sm.appendChild(fx); d.appendChild(sm);
  return d;
}
var phoneTopicChanged = false;
// True from the moment the owner asks for the phone steps (Set up, or a new topic) until they leave
// the Alerts tab. Opening the tab draws the rows again, and without this the row they just asked
// for would be drawn closed.
var phoneStepsWanted = false;
function renderPhone(box, a, onHome) {
  clear(box);
  // The Alerts tab shows the question and the "off" note in a card; once alerts are on it shows
  // three folded rows instead, and the rows are the cards.
  if (!onHome) box.classList.add("card");
  if (a.state === "undecided") {
    box.appendChild(el("strong", "Get alerts on your phone?"));
    box.appendChild(el("p", "If something needs you (the payment wallet is unreachable, a payment can't be matched to an order, a withdrawal fails) we can send a short message to your phone. Messages never contain amounts or addresses. It's free and takes about a minute.", "muted"));
    var btns = el("div", "", "btns");
    // Home only asks the question. The steps (topic name, test alert) live in
    // Settings, so after "Set up" we take the owner there instead of letting the card vanish.
    var hmsg = el("p", "", "msg hidden"); hmsg.id = "phone-home-msg";
    var both = [];
    function hfail(e) {
      both.forEach(function (x) { x.disabled = false; });
      hmsg.className = "msg bad"; hmsg.textContent = (e && e.message) ? e.message : "That didn't work. Please try again.";
    }
    var yes = phoneBtn("Set up phone alerts", function () {
      both.forEach(function (x) { x.disabled = true; });
      phoneAct("/admin/alerts/enable", {}, function (e) {
        if (e) return hfail(e);
        loadPhone(true);
      });
    });
    var no = phoneBtn("No thanks", function () {
      both.forEach(function (x) { x.disabled = true; });
      phoneAct("/admin/alerts/disable", {}, function (e) { if (e) return hfail(e); loadPhone(); });
    }, true);
    both.push(yes, no);
    btns.appendChild(yes); btns.appendChild(no);
    box.appendChild(btns);
    box.appendChild(hmsg);
    return;
  }
  if (onHome) return;
  if (a.state === "off") {
    box.appendChild(el("p", "Phone alerts are off. You will only see problems when you open this dashboard.", "muted"));
    var b2 = el("div", "", "btns");
    b2.appendChild(phoneBtn("Turn phone alerts on", function () { phoneAct("/admin/alerts/enable", {}, function () { loadPhone(); }); }));
    box.appendChild(b2);
    return;
  }
  box.classList.remove("card");
  var host = a.server.replace(/^https?:\/\//, "");
  // Three rows, all closed until the owner opens one (like Settings): the phone steps, an own ntfy
  // server, a new topic name. Each row holds its own boxes and messages, so nothing it needs sits
  // inside another row that may be closed.
  var main = phoneFold("phone-main", "Connect your phone and test it", "Install the ntfy app, add your topic name, send a test alert, and choose what you hear about.");
  if (phoneStepsWanted && !onHome) main.open = true;
  var m = el("div", "", "card"); main.appendChild(m);
  box.appendChild(main);
  m.appendChild(el("p", "1. On your phone, install the free \"ntfy\" app (App Store or Google Play).", "muted"));
  m.appendChild(el("p", "2. Open it, tap +, and type this topic name exactly (press \"Show topic name\" to see it)" + (a.server !== a.default_server ? ", and use the server " + host : "") + ":", "muted"));
  // The topic name is a secret: anyone who knows it can read the alerts. It stays hidden until the
  // owner presses Show, and is hidden again every time this section is drawn (opening the tab,
  // saving a server, a new topic), so a screenshot or a shared screen does not give it away. While
  // it is hidden the name is not on the page at all, only dots; Copy uses the name kept here.
  var topicDots = "\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022";
  var topicShown = false;
  var t = el("div", topicDots, "secret"); t.id = "phone-topic"; m.appendChild(t);
  var trow = el("div", "", "btns");
  var showTopic = el("button", "Show topic name"); showTopic.type = "button"; showTopic.id = "phone-topic-show";
  showTopic.addEventListener("click", function () {
    topicShown = !topicShown;
    t.textContent = topicShown ? a.topic : topicDots;
    showTopic.textContent = topicShown ? "Hide topic name" : "Show topic name";
  });
  var c = el("button", "Copy"); c.type = "button"; c.id = "phone-topic-copy";
  c.addEventListener("click", function () {
    if (navigator.clipboard) navigator.clipboard.writeText(a.topic).then(function () { c.textContent = "Copied"; });
  });
  trow.appendChild(showTopic); trow.appendChild(c); m.appendChild(trow);
  m.appendChild(el("p", "Keep this topic private: anyone who knows it could read your alerts. It stays hidden here until you press Show, so a screenshot or a shared screen does not give it away.", "muted"));
  // Kept through re-draws (opening the tab draws it again) until a test alert gets through or
  // alerts are turned off, so the "subscribe now" note cannot vanish before it is read.
  if (phoneTopicChanged) {
    var moved = el("p", "This is your NEW topic name. Your phone is not getting alerts yet: open \"Connect your phone and test it\" below, press \"Show topic name\", subscribe to it in the ntfy app now, then press \"Send a test alert\". The old topic name was told that alerts moved and is silent from now on.", "msg bad");
    moved.id = "phone-moved";
    // Outside the rows, so it stays in view even while they are closed.
    box.insertBefore(moved, main);
  }
  var link = "ntfy://" + host + "/" + a.topic;
  var q = el("p", "On the same phone as the ntfy app, you can instead tap: ", "muted");
  // No href: an address holding the topic would show in a computer browser's status bar on hover.
  // The address is only made when the link is pressed.
  var ln = el("a", "open in ntfy"); ln.id = "phone-open-ntfy";
  ln.setAttribute("role", "link"); ln.tabIndex = 0; ln.style.cursor = "pointer";
  function openNtfy(ev) {
    if (ev.type === "keydown" && ev.key !== "Enter") return;
    ev.preventDefault(); window.location.href = link;
  }
  ln.addEventListener("click", openNtfy); ln.addEventListener("keydown", openNtfy);
  q.appendChild(ln);
  m.appendChild(q);
  var msg = el("p", "", "msg hidden"); msg.id = "phone-msg";
  var row2 = el("div", "", "btns");
  row2.appendChild(phoneBtn("Send a test alert", function (b) {
    phoneAct("/admin/alerts/test", {}, function (e) {
      b.disabled = false; msg.classList.remove("hidden");
      msg.className = "msg " + (e ? "bad" : "ok");
      msg.textContent = e ? e.message : "Sent. It should appear on your phone in a few seconds.";
      if (!e) { phoneTopicChanged = false; var mv = $("phone-moved"); if (mv) mv.remove(); }
    });
  }));
  // Turning working alerts off asks for a code, but only while two-step sign-in is on (the box is
  // hidden otherwise, like the others). The own-server row has its own code box.
  var cw = field("phone-code", "Code from your authenticator app (needed to turn alerts off)", "tel", "6 digits");
  cw.className = "needcode" + (twofaOn ? "" : " hidden");
  function phoneCode() { var i = $("phone-code"); return i ? i.value : ""; }
  m.appendChild(cw);
  row2.appendChild(phoneBtn("Turn phone alerts off", function (b) {
    phoneAct("/admin/alerts/disable", { code: phoneCode() }, function (e) {
      if (e) { b.disabled = false; msg.classList.remove("hidden"); msg.className = "msg bad"; msg.textContent = e.message; } else { phoneTopicChanged = false; loadPhone(); }
    });
  }, true));
  m.appendChild(row2);
  m.appendChild(msg);
  var al = document.createElement("label"); al.textContent = "Tell me about payments"; al.setAttribute("for", "phone-activity"); m.appendChild(al);
  var sel = document.createElement("select"); sel.id = "phone-activity";
  [["daily", "Once a day (recommended)"], ["each", "Every payment"], ["off", "Not at all"]].forEach(function (o) {
    var op = document.createElement("option"); op.value = o[0]; op.textContent = o[1]; if (a.activity === o[0]) op.selected = true; sel.appendChild(op);
  });
  sel.addEventListener("change", function () {
    phoneAct("/admin/alerts/activity", { mode: sel.value }, function (e) {
      msg.classList.remove("hidden"); msg.className = "msg " + (e ? "bad" : "ok");
      msg.textContent = e ? e.message : "Saved. These messages only say how many payments arrived, never amounts.";
    });
  });
  m.appendChild(sel);
  m.appendChild(el("p", "Once a day means one short message, and only on days with payments. It reminds you to compare with your own wallet. Messages never contain amounts or addresses.", "muted"));
  var wk = document.createElement("label"); wk.style.display = "block"; wk.style.margin = "12px 0";
  var wb = document.createElement("input"); wb.type = "checkbox"; wb.id = "phone-weekly"; wb.checked = a.weekly !== "off";
  wk.appendChild(wb); wk.appendChild(document.createTextNode(" A short summary every Monday: how many payments and transfers, and whether anything needs you"));
  wb.addEventListener("change", function () {
    phoneAct("/admin/alerts/weekly", { on: wb.checked }, function (e) {
      msg.classList.remove("hidden"); msg.className = "msg " + (e ? "bad" : "ok");
      msg.textContent = e ? e.message : (wb.checked ? "Saved. The summary comes on Monday afternoon (UTC), counts only." : "Saved. No Monday summary.");
      if (e) wb.checked = !wb.checked;
    });
  });
  m.appendChild(wk);
  var own = phoneFold("phone-ownserver", "Use my own ntfy server (advanced)", "Only if you run your own ntfy server instead of the free one.");
  var ob = el("div", "", "card"); own.appendChild(ob);
  ob.appendChild(field("phone-server", "Your ntfy server address", "text", "https://ntfy.example.com"));
  var ocw = field("phone-server-code", "Code from your authenticator app", "tel", "6 digits");
  ocw.className = "needcode" + (twofaOn ? "" : " hidden");
  ob.appendChild(ocw);
  var omsg = el("p", "", "msg hidden"); omsg.id = "phone-server-msg";
  var obtn = el("div", "", "btns");
  obtn.appendChild(phoneBtn("Save server", function (b) {
    omsg.className = "msg hidden";
    phoneAct("/admin/alerts/enable", { server: $("phone-server").value, code: $("phone-server-code").value }, function (e) {
      b.disabled = false;
      if (e) { omsg.className = "msg bad"; omsg.textContent = e.message; } else loadPhone();
    });
  }, true));
  ob.appendChild(obtn); ob.appendChild(omsg);
  box.appendChild(own);
  // A new topic name, for when the old one got out (a screenshot, a shared screen) or a lost phone
  // is still subscribed. It stops alerts reaching the phone until it subscribes again, so the
  // warning comes first and nothing happens until the owner presses the second, red button.
  var ntf = phoneFold("phone-newtopic", "Make a new topic name", "If the old name got out, or a phone was lost.");
  var nt = el("div", "", "card"); ntf.appendChild(nt);
  nt.appendChild(el("p", "Warning: your phone will stop getting alerts until you subscribe it to the new name. Do it on your phone right after you press the button, and then press \"Send a test alert\". We send one last message to the old topic saying that alerts moved, and nothing more after that, so anyone who knew the old name hears nothing from now on.", "msg bad"));
  nt.appendChild(el("p", "If you do nothing after pressing it, you will not hear about problems with your payments on your phone. You will only see them here.", "muted"));
  var nrow = el("div", "", "btns");
  var ask = phoneBtn("Make a new topic name", function (b) {
    b.disabled = false; ask.classList.add("hidden"); sure.classList.remove("hidden");
  }, true);
  nrow.appendChild(ask);
  nt.appendChild(nrow);
  // The same three things, in the same order, as the payout address and the other protected
  // actions: the admin password, then the code from the authenticator app (only while two-step
  // sign-in is on; "Use a passkey instead" appears under it by itself), then the buttons.
  var sure = el("div", "", "hidden"); sure.id = "phone-newtopic-box";
  var pwf = field("nt-pw", "Admin password", "password");
  pwf.querySelector("input").autocomplete = "current-password";
  sure.appendChild(pwf);
  var ncw = el("div"); ncw.className = "needcode" + (twofaOn ? "" : " hidden");
  ncw.appendChild(field("nt-code", "Code from your authenticator app (or a backup code)", "tel", "6 digits"));
  sure.appendChild(ncw);
  var nmsg = el("p", "", "msg hidden"); nmsg.id = "phone-newtopic-msg";
  var nbtns = el("div", "", "btns");
  var go = phoneBtn("Yes, change it: I will subscribe my phone to the new name now", function (b) {
    nmsg.className = "msg hidden";
    phoneAct("/admin/alerts/new-topic", { admin_password: $("nt-pw").value, code: $("nt-code").value.trim() }, function (e) {
      if (e) { b.disabled = false; nmsg.className = "msg bad"; nmsg.textContent = e.message; return; }
      phoneTopicChanged = true; loadPhone(true);
    });
  });
  go.id = "phone-newtopic-go";
  var cancel = phoneBtn("Cancel", function (b) {
    b.disabled = false; nmsg.className = "msg hidden";
    $("nt-pw").value = ""; pkShowCodeBox($("nt-code"), true);
    sure.classList.add("hidden"); ask.classList.remove("hidden");
  }, true);
  nbtns.appendChild(go); nbtns.appendChild(cancel);
  sure.appendChild(nbtns); sure.appendChild(nmsg);
  nt.appendChild(sure);
  box.appendChild(ntf);
}
function loadPhone(openSteps) {
  api("POST", "/admin/alerts/status", {}).then(function (a) {
    var h = $("phone-home"), s = $("phone-set");
    renderPhone(h, a, true);
    h.classList.toggle("hidden", a.state !== "undecided");
    renderPhone(s, a, false);
    if (openSteps && a.state === "on") {
      // Pressing Set up (or making a new topic) is the owner asking for the steps, so that row opens;
      // every other time the three rows start closed.
      phoneStepsWanted = true;
      show("alerts"); var pm = $("phone-main"); if (pm) pm.open = true;
      try { s.scrollIntoView({ block: "start" }); } catch (e) {}
    }
  }).catch(function () {
    retryCard($("phone-home"), "We couldn't check your alert settings.", loadPhone);
    retryCard($("phone-set"), "We couldn't check your alert settings.", loadPhone);
  });
}

var pwChanged = false;
var EBP_MODE = "";
var KIND = { sweep: "Transfer to your wallet", sweep_ark: "Transfer to your wallet (Ark)", sweep_onchain: "Transfer to your wallet (on-chain)", sweep_refused: "Transfer blocked: payout address problem", renew: "Routine wallet upkeep", consolidate: "Tidy-up", offboard: "Withdrawal", exit_start: "Emergency withdrawal started", exit_claim: "Emergency withdrawal sent to your address", exit_leftover: "Fee money sent back" };
// Optional first-payment check on Home: shown until one payment has been paid
// or the owner skips it. Never blocks anything. "Skip" is remembered only in this browser.
var TEST_SKIP_KEY = "ebp_test_payment_skipped";
function testSkipped() { try { return localStorage.getItem(TEST_SKIP_KEY) === "1"; } catch (e) { return false; } }
function loadTestPrompt() {
  var c = $("test-prompt");
  if (testSkipped()) { c.classList.add("hidden"); return; }
  Promise.all([api("GET", "/api/v1/invoices?status=paid&limit=1"), api("GET", "/api/v1/invoices?status=overpaid&limit=1")]).then(function (r) {
    clear(c);
    if (r[0].length || r[1].length) { c.classList.add("hidden"); return; }
    c.appendChild(el("h3", "Test payment: not done yet (optional)"));
    c.appendChild(el("p", "Pay yourself 1,000 sats over Lightning to check that your server really receives money. It takes about a minute. You need a Lightning wallet with a few spare sats for the network fee.", "muted"));
    c.appendChild(el("p", EBP_MODE === "live" ? "This server uses real money. The 1,000 sats are a real payment: they land on your server like any other sale and are paid out to your own wallet later." : "This is a test server, so the coins are play money.", "muted"));
    var b = el("div", "", "btns");
    var go = el("button", "Try a test payment", "primary"); go.type = "button";
    go.addEventListener("click", function () { show("orders"); try { $("tp-sats").value = "1000"; tpPreview(); $("tp-sats").focus(); } catch (e) {} });
    var sk = el("button", "Skip for now", ""); sk.type = "button";
    sk.addEventListener("click", function () { try { localStorage.setItem(TEST_SKIP_KEY, "1"); } catch (e) {} c.classList.add("hidden"); });
    b.appendChild(go); b.appendChild(sk); c.appendChild(b);
    c.classList.remove("hidden");
  }).catch(function () { c.classList.add("hidden"); });
}

// Payment cheer: a little weightlifter on Home when a payment arrives. Pure fun, never part of
// the money path: it only reads the payments list the Payments tab already reads, runs at most
// once a minute, and any failure (network, picture, odd answer) is swallowed on purpose.
var CHEER = { seen: null, last: 0, hide: null };
function cheerCheck() {
  try {
    if (document.hidden || $("v-home").classList.contains("hidden")) return;
    api("GET", "/api/v1/invoices?limit=50").then(function (list) {
      try {
        var now = Date.now(), fresh = [], ids = {};
        (list || []).forEach(function (i) {
          if (i.status !== "paid" && i.status !== "overpaid") return;
          ids[i.id] = true;
          if (CHEER.seen && !CHEER.seen[i.id] && i.paid_at && now - Date.parse(i.paid_at) < 180000) fresh.push(i);
        });
        var first = !CHEER.seen, wait = !first && fresh.length && now - CHEER.last < 60000;
        // A payment held back by the once-a-minute limit stays new, so it cheers at the next chance.
        if (wait) fresh.forEach(function (i) { delete ids[i.id]; });
        CHEER.seen = Object.assign(CHEER.seen || {}, ids);
        if (first || !fresh.length || wait) return;
        CHEER.last = now;
        cheer(fresh);
      } catch (e) { /* the cheer is optional */ }
    }).catch(function () { /* optional */ });
  } catch (e) { /* optional */ }
}
function cheer(fresh) {
  var box = $("cheer"); if (!box) return;
  var sats = fresh.reduce(function (t, i) { return t + (Number(i.amount_sats) || 0); }, 0);
  var lines = ["You just made Bitcoin!", "Cha-ching! Bitcoin, earned.", "Another sale, in bitcoin. Nice lift!", "You are officially a Bitcoin business."];
  var img = document.createElement("img");
  img.alt = ""; img.className = "cheer-pic";
  img.onerror = function () { box.classList.add("hidden"); };
  img.src = "/assets/mascot/lifter.png";
  var text = el("div", "", "cheer-text");
  text.appendChild(el("div", fresh.length > 1 ? fresh.length + " new payments!" : "New payment!", "cheer-h"));
  text.appendChild(el("div", lines[Math.floor(Math.random() * lines.length)], ""));
  if (sats > 0) text.appendChild(el("div", "+" + fmtSats(sats), "muted"));
  clear(box); box.appendChild(img); box.appendChild(text);
  // A few coins float up out of the card (no animation for people who ask for reduced motion).
  var coins = el("div", "", "coins");
  for (var ci = 0; ci < 8; ci++) {
    var coin = document.createElement("i");
    coin.style.left = (10 + Math.random() * 80) + "%";
    coin.style.animationDelay = (Math.random() * 0.5) + "s";
    coins.appendChild(coin);
  }
  box.appendChild(coins);
  box.classList.remove("hidden");
  if (cheerSoundOn()) kaChing();
  // Fresh numbers on Home (balance, Received so far, milestones) without a reload.
  try { loadHome(); } catch (e) { /* optional */ }
  clearTimeout(CHEER.hide);
  CHEER.hide = setTimeout(function () { box.classList.add("hidden"); }, 9000);
}
setInterval(cheerCheck, 15000);

// The optional "ka-ching" for a new payment: off until the owner turns it on in this browser
// (Home, under the balance). Made on the spot with the browser's own sound engine, so there is no
// sound file to load. Any failure (no sound engine, the browser not yet allowing sound) is silent.
var CHEER_SOUND_KEY = "ebp-cheer-sound";
function cheerSoundOn() {
  try { return localStorage.getItem(CHEER_SOUND_KEY) === "1"; } catch (e) { return false; }
}
function kaChing() {
  try {
    var AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return;
    var ctx = new AC(), t = ctx.currentTime;
    [[1318.5, 0], [1760, 0.09], [2637, 0.16]].forEach(function (n) {
      var o = ctx.createOscillator(), g = ctx.createGain();
      o.type = "triangle";
      o.frequency.setValueAtTime(n[0], t + n[1]);
      g.gain.setValueAtTime(0.0001, t + n[1]);
      g.gain.exponentialRampToValueAtTime(0.25, t + n[1] + 0.01);
      g.gain.exponentialRampToValueAtTime(0.0001, t + n[1] + 0.45);
      o.connect(g); g.connect(ctx.destination);
      o.start(t + n[1]); o.stop(t + n[1] + 0.5);
    });
    if (ctx.resume) ctx.resume();
    setTimeout(function () { try { ctx.close(); } catch (e) {} }, 1200);
  } catch (e) { /* optional */ }
}
function soundToggle() {
  var b = el("button", "", "linkish"); b.type = "button"; b.id = "sound-toggle";
  function label() { b.textContent = "Sound for new payments: " + (cheerSoundOn() ? "On" : "Off"); }
  label();
  b.addEventListener("click", function () {
    var on = !cheerSoundOn();
    try { localStorage.setItem(CHEER_SOUND_KEY, on ? "1" : "0"); } catch (e) {}
    label();
    if (on) kaChing();  // a preview, and the tap lets the browser play sound later
  });
  return b;
}

// Milestones of money received (first payment, 100,000 sats, 500,000, then every million). The
// server says which one was reached; the page celebrates each one once in this browser. The first
// look only remembers where things stand, so nothing from the past is celebrated. Pure fun: any
// failure (storage blocked, odd answer) is swallowed and simply means no celebration.
var MS_KEY = "ebp-milestone-seen";
function milestoneLabel(m) {
  return m === 1 ? "Your first payment!" : Number(m).toLocaleString("en-US") + " sats received!";
}
function confetti() {
  try {
    var box = el("div", "", "confetti"), colors = ["#f7931a", "#2ecc71", "#3498db", "#f1c40f", "#e74c3c", "#9b59b6"];
    for (var i = 0; i < 60; i++) {
      var c = document.createElement("i");
      c.style.left = (Math.random() * 100) + "%";
      c.style.background = colors[i % colors.length];
      c.style.animationDuration = (2.2 + Math.random() * 1.8) + "s";
      c.style.animationDelay = (Math.random() * 0.6) + "s";
      box.appendChild(c);
    }
    document.body.appendChild(box);
    setTimeout(function () { if (box.parentNode) box.parentNode.removeChild(box); }, 5000);
  } catch (e) { /* optional */ }
}
function showMilestone(m) {
  var box = $("milestone"); if (!box) return;
  clear(box);
  var img = document.createElement("img");
  img.alt = ""; img.className = "cheer-pic";
  img.onerror = function () { if (img.parentNode) img.parentNode.removeChild(img); };
  img.src = "/assets/mascot/lifter.png";
  var text = el("div", "", "cheer-text");
  text.appendChild(el("div", "Milestone", "muted"));
  text.appendChild(el("div", milestoneLabel(m), "ms-h"));
  text.appendChild(el("div", m === 1 ? "Your shop just took its first Bitcoin payment. Welcome to Bitcoin business." : "A milestone for your shop, orders and invoices together. Keep going.", ""));
  var x = el("button", "Nice!", "ms-close"); x.type = "button"; x.id = "milestone-close";
  x.addEventListener("click", function () { box.classList.add("hidden"); });
  x.style.marginTop = "10px"; text.appendChild(x);
  box.appendChild(img); box.appendChild(text);
  box.classList.remove("hidden");
  confetti();
}
function milestoneCheck(m) {
  try {
    m = Number(m || 0);
    if (!(m > 0)) return;
    var seen = null;
    try { seen = localStorage.getItem(MS_KEY); } catch (e) { return; }
    try { localStorage.setItem(MS_KEY, String(m)); } catch (e) { return; }
    if (seen === null || !(m > Number(seen))) return;
    showMilestone(m);
  } catch (e) { /* optional */ }
}

function loadHome() {
  api("GET", "/api/v1/admin/status").then(function (s) {
    var h = $("health"); clear(h);
    var mb = $("mode-banner");
    EBP_MODE = s.mode || "";
    renderPrompt();
    if (s.mode === "live") { mb.textContent = "REAL MONEY. Experimental: keep amounts small."; mb.classList.remove("hidden"); }
    else if (s.mode === "test") { mb.textContent = "TEST MODE: play money (signet). Nothing here is real."; mb.classList.remove("hidden"); }
    loadVersion();
    USD = s.usd_per_btc > 0 ? Number(s.usd_per_btc) : null;
    var dc = s.display_currency || null;
    // Older servers send only the dollar price.
    FIAT = dc ? (dc.per_btc > 0 ? { code: dc.code, rate: Number(dc.per_btc) } : null) : (USD ? { code: "USD", rate: USD } : null);
    DISPLAY = dc;
    if (s.brand) applyDashBrand(s.brand);
    // Home refreshes every few seconds: leave the menu alone while someone is using it.
    if (document.activeElement !== $("cur-select")) renderCurrency();
    tpPreview();
    loadTestPrompt();
    var w = s.wallet || {};
    NEXT_ROUND_AT = w.next_round_at || null;
    // The automatic transfer sends everything in one piece, so it waits while any coin is being
    // renewed by the Ark server. That wait leaves no line of its own, so Home adds one.
    // Coins the wallet's own round list holds count too, whoever started the round (the wallet can
    // renew coins by itself, and its balance figure does not always show it).
    IN_ROUND = { sats: Number(w.in_round_sats || 0), coins: Number(w.in_round_coins || 0) };
    SWEEP_WAITS = !!(s.payout_set && (Number((s.counters || {}).renewals_waiting || 0) > 0 || IN_ROUND.sats > 0) && Number(w.offchain_sats || 0) + Number(w.in_transit_sats || 0) > 0);
    var go = { late: "alerts", webhooks: "hooks", reserve: "set", backup: "backup" };
    var sym = { ok: "\u2713 ", warn: "! ", bad: "\u2715 " };
    // One summary line first: all good, or how many things need a look. Problems come first.
    var checks = (s.checks || []).slice(), bad = checks.filter(function (k) { return k.level !== "ok"; }).length;
    var sum = el("div", bad ? "! " + (bad === 1 ? "1 thing needs a look" : bad + " things need a look") : "\u2713 All good", "hsum " + (bad ? "warn" : "ok"));
    h.appendChild(sum);
    checks.sort(function (a, b) { return (a.level === "ok") - (b.level === "ok"); });
    checks.forEach(function (k) {
      var d = el("div", "", "check" + (k.level === "ok" ? " check-ok" : ""));
      d.appendChild(el("div", (sym[k.level] || "") + k.title, k.level));
      if (k.level !== "ok") d.appendChild(el("div", k.detail, "muted"));
      if (k.level !== "ok" && k.steps && k.steps.length) {
        // Quick steps, in order. A github.com address in a step becomes a link.
        var ol = document.createElement("ol"); ol.className = "check-steps muted";
        k.steps.forEach(function (t) {
          var li = document.createElement("li");
          String(t).split(/(https:\/\/github\.com\/[^\s]+)/).forEach(function (part, i) {
            if (i % 2 === 1) { var a = document.createElement("a"); a.href = part; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = part; li.appendChild(a); }
            else if (part) li.appendChild(document.createTextNode(part));
          });
          ol.appendChild(li);
        });
        d.appendChild(ol);
      }
      if (go[k.id] && k.level !== "ok") {
        d.style.cursor = "pointer";
        d.addEventListener("click", function () {
          if (go[k.id] === "backup") { show("set"); openFold("fold-backup"); } else show(go[k.id]);
        });
      }
      if (k.id === "transfer_unknown") {
        // The server could not tell whether a transfer went out. The owner checks their own
        // wallet and says which; nothing is sent until then, so nothing can be sent twice.
        var tb = el("div", "", "");
        [["arrived", "It arrived"], ["not_arrived", "It did not arrive"]].forEach(function (o) {
          var b = el("button", o[1], "small"); b.type = "button"; b.style.marginTop = "8px"; b.style.marginRight = "8px";
          b.addEventListener("click", function () {
            askConfirm({ title: o[1] + "?", body: o[0] === "arrived" ? "You checked your payout wallet and the money is there." : "You checked your payout wallet and the money is not there. The server will then send it again with the next transfer, so be sure: if it did arrive, it would be sent twice.", cancel: "Not yet", ok: "Yes", danger: false }).then(function (yes) {
              if (!yes) return;
              b.disabled = true;
              api("POST", "/admin/transfer-outcome", { outcome: o[0] }).then(loadHome).catch(function (e) { b.textContent = e.message; b.disabled = false; });
            });
          });
          tb.appendChild(b);
        });
        d.appendChild(tb);
      }
      h.appendChild(d);
    });
    // The balance, wallet style: big sats, money on the line under it.
    var bal = $("balance"); clear(bal);
    if (w.offchain_sats !== undefined) {
      var transit = Number(w.in_transit_sats || 0), total = Number(w.offchain_sats) + transit;
      bal.appendChild(el("div", "Held on your server", "bal-label"));
      bal.appendChild(el("div", total.toLocaleString("en-US") + " sats", "bal-sats"));
      if (FIAT) bal.appendChild(el("div", fmtSats(total).replace(/^.*\(|\)$/g, ""), "bal-fiat"));
      if (transit > 0) bal.appendChild(el("div", fmtSats(transit) + " of this is still arriving or being renewed. It is yours; it just cannot be moved for a few minutes.", "muted"));
      if (IN_ROUND.sats > transit) bal.appendChild(el("div", fmtSats(IN_ROUND.sats) + " of this is being renewed by the Ark server. It is yours; it cannot be moved until the renewal is done.", "muted"));
      bal.appendChild(el("div", s.payout_set ? "Sent on to your own wallet automatically." : "Set where your money goes in Settings.", "bal-note"));
      // The server's own total of counted payments (orders and invoices); shown, never worked out here.
      var rc = s.counters || {}, rn = Number(rc.payments_counted || 0);
      milestoneCheck(rc.milestone_sats);
      if (rc.received_sats_total !== undefined && rn > 0) {
        var rl = el("div", "Received so far: " + fmtSats(Number(rc.received_sats_total)) + " in " + rn.toLocaleString("en-US") + (rn === 1 ? " payment" : " payments") + ", orders and invoices together.", "muted");
        rl.id = "bal-received"; bal.appendChild(rl);
      }
      bal.appendChild(soundToggle());
      bal.classList.remove("hidden");
    } else { bal.classList.add("hidden"); }
    var c = s.counters || {}, a = $("attention"); clear(a);
    var n = 0;
    function add(label, count, view) { if (count > 0) { n++; var r = row(label, String(count), "bad"); r.style.cursor = "pointer"; r.addEventListener("click", function () { show(view); }); a.appendChild(r); } }
    add("Payments that need you", c.unmatched_payments_open || 0, "alerts");
    add("Notifications failing to reach your shop", c.webhooks_failed || 0, "hooks");
    if (!n) a.appendChild(el("span", "Nothing needs your attention.", "ok"));
    a.appendChild(row("Open orders", String(c.invoices_pending || 0)));
    var b = $("alert-badge"); var open = c.unmatched_payments_open || 0; b.textContent = String(open); b.classList.toggle("hidden", !open);
    loadSettlementLists();
  }).catch(function (e) { var h = $("health"); clear(h); h.appendChild(el("span", e.message, "bad")); });
}

// When the Ark server's next round starts (set by loadHome while a renewal is waiting for one).
var NEXT_ROUND_AT = null;
var SWEEP_WAITS = false;
var IN_ROUND = { sats: 0, coins: 0 };
function nextRoundText() {
  var t = NEXT_ROUND_AT ? Date.parse(NEXT_ROUND_AT) : NaN;
  if (isNaN(t)) return "";
  var mins = Math.ceil((t - Date.now()) / 60000);
  if (mins <= 0) return "Next round: starting any moment now";
  if (mins === 1) return "Next round in: 1 minute";
  if (mins < 60) return "Next round in: " + mins + " minutes";
  var h = Math.floor(mins / 60), m = mins % 60;
  return "Next round in: " + h + (h === 1 ? " hour" : " hours") + (m ? " " + m + (m === 1 ? " minute" : " minutes") : "");
}
// Transfer and upkeep statuses as pills (the server's own word stays in the label's title).
var SETTLE_ST = {
  broadcast: ["\u2713", "Sent", "st-ok"], done: ["\u2713", "Done", "st-ok"], confirmed: ["\u2713", "Done", "st-ok"],
  sending: ["\u2192", "Sending", ""], requested: ["\u25cb", "Asked", ""], waiting: ["\u25cb", "Waiting", ""],
  failed: ["!", "Failed", "st-warn"], unknown: ["?", "Unclear", "st-warn"]
};
var settleLine = function (x) {
  // A held-back transfer whose money went out with a later one: sent, not waiting forever.
  var d = x.sent_later ? ["\u2713", "Sent later", "st-ok"] : SETTLE_ST[x.status], money = FIAT ? fmtSats(x.amount_sats).replace(/^.*\(|\)$/g, "") + " \u00b7 " : "";
  var r = el("div", "", "prow"), l = el("span", "", "pl");
  // An emergency-withdrawal line with no amount: the wallet did not say (claiming, or sending
  // everything); what arrived is in the payout wallet.
  var noAmount = /^exit_/.test(x.kind) && !(x.amount_sats > 0);
  if (noAmount) money = "";
  l.appendChild(el("span", noAmount ? "Amount: see your wallet" : Number(x.amount_sats).toLocaleString("en-US") + " sats", "pa"));
  l.appendChild(el("span", (KIND[x.kind] || x.kind) + " \u00b7 " + money + when(x.created_at), "pd"));
  r.appendChild(l);
  var pl = el("span", "", "st " + (d ? d[2] : "")), pi = el("span", d ? d[0] : ""); pi.setAttribute("aria-hidden", "true");
  pl.appendChild(pi); pl.appendChild(document.createTextNode(d ? d[1] : String(x.status))); pl.title = String(x.status);
  r.appendChild(pl);
  if (x.kind === "renew" && (x.status === "requested" || x.status === "waiting") && nextRoundText()) {
    var wr = document.createElement("div");
    wr.appendChild(r); wr.appendChild(el("div", nextRoundText() + ". The Ark server renews coins in rounds, and on real money they are about an hour apart. Nothing is wrong while this waits.", "muted"));
    return wr;
  }
  // An on-chain transfer that has been handed to the Bitcoin network: say so and link to the
  // transaction, because confirming can take a while (mempool.space shows how far it is).
  if (x.kind === "sweep_onchain" && x.status === "broadcast" && x.txid) {
    var ow = document.createElement("div");
    ow.appendChild(r);
    var recent = (Date.now() - Date.parse(x.created_at)) < 86400000;
    ow.appendChild(el("div", recent ? "Sent to the Bitcoin network. Confirming can take a while, from minutes to hours when fees are low. The link shows how many confirmations it has." : "On-chain transaction:", "muted"));
    var a = document.createElement("a");
    a.href = mempoolTxUrl(x.destination, x.txid); a.target = "_blank"; a.rel = "noopener noreferrer";
    a.textContent = "View this transaction on mempool.space";
    var lw = document.createElement("div"); lw.appendChild(a); ow.appendChild(lw);
    return ow;
  }
  if (x.status === "sending") {
    var sw = document.createElement("div");
    sw.appendChild(r); sw.appendChild(el("div", "Handing this transfer to the wallet. This line updates when the wallet answers.", "muted"));
    return sw;
  }
  if (x.sent_later) {
    var lw2 = document.createElement("div");
    lw2.appendChild(r); lw2.appendChild(el("div", "This was too small or not ready to send on its own. It went out with a later transfer.", "muted"));
    return lw2;
  }
  var why = x.status === "failed" || x.status === "unknown" || (x.status === "waiting" && x.kind !== "renew");
  if (!why || !x.detail) return r;
  // Say WHY it failed or is waiting, in the server's own words, right under the line.
  var w = document.createElement("div");
  w.appendChild(r); w.appendChild(el("div", (x.status === "waiting" ? "Waiting: " : "Why: ") + x.detail, "muted"));
  return w;
};
// Where to look a transaction up. Real-money addresses (bc1, 1, 3) use the main site; the test
// network (signet) has its own pages.
function mempoolTxUrl(address, txid) {
  var a = String(address || "").toLowerCase();
  var main = a.indexOf("bc1") === 0 || a.charAt(0) === "1" || a.charAt(0) === "3";
  return "https://mempool.space/" + (main ? "" : "signet/") + "tx/" + txid;
}
function loadSettlementList(group, key, boxId) {
  api("GET", "/api/v1/admin/settlements?group=" + group + "&" + pageQuery(key)).then(function (list) {
    var box = $(boxId); clear(box);
    var again = function () { loadSettlementList(group, key, boxId); };
    if (pageGone(key, list.length, again)) return;
    if (group === "transfers" && SWEEP_WAITS && PAGE[key] === 0) {
      var pw = document.createElement("div");
      pw.appendChild(row("Next transfer to your wallet", "waiting"));
      var nr = nextRoundText();
      var held = IN_ROUND.sats > 0 ? fmtSats(IN_ROUND.sats) + " in " + IN_ROUND.coins + (IN_ROUND.coins === 1 ? " coin is" : " coins are") + " being renewed by the Ark server. " : "";
      pw.appendChild(el("div", held + "Waiting for the Ark server to refresh your coins before sending. Your money then goes out all together." + (nr ? " " + nr + "." : ""), "muted"));
      box.appendChild(pw);
    }
    list.slice(0, PAGE_SIZE[key]).forEach(function (x) { box.appendChild(settleLine(x)); });
    if (!list.length && !(group === "transfers" && SWEEP_WAITS)) box.appendChild(el("span", "None yet.", "muted"));
    pagerFor(box, key, list.length, again);
  }).catch(function (e) { $(boxId).textContent = e.message; });
}
function loadSettlementLists() {
  loadSettlementList("transfers", "sweeps", "sweeps");
  loadSettlementList("upkeep", "upkeep", "upkeep");
}

$("tp-go").addEventListener("click", function () {
  var sats = parseInt($("tp-sats").value, 10);
  if (!(sats > 0)) { say("tp-msg", "Enter a whole number of sats, like 1000.", true); return; }
  var b = $("tp-go"); b.disabled = true; $("tp-link-box").classList.add("hidden");
  api("POST", "/api/v1/invoices", { sats: sats, metadata: { source: "admin test payment" } }).then(function (inv) {
    $("tp-link").href = inv.checkout_url; $("tp-link-box").classList.remove("hidden");
    say("tp-msg", "Created. Open the checkout page and pay it from your wallet; it will show up below once paid.");
    loadOrders();
  }).catch(function (e) { say("tp-msg", e.message, true); }).then(function () { b.disabled = false; });
});

// Under the test-payment amount: what it is worth in dollars (only when a price is known).
function tpPreview() {
  var n = parseInt($("tp-sats").value, 10);
  $("tp-usd").textContent = n > 0 && FIAT ? "That is " + fmtSats(n) + "." : "";
}
$("tp-sats").addEventListener("input", tpPreview);

var smallCoin = 1300, minFloor = 1500, minKind = "ark", minTimer = null, exitMin = 50000, reserveFloor = 5000;
function plainSats(n) { return Number(n).toLocaleString("en-US") + " sats"; }

// The smallest amount that is sent on. Each kind of payout address has a hard
// floor; under it the page explains why (the server refuses it too).
function floorWhy(kind, n) {
  var fl = plainSats(minFloor);
  if (kind === "onchain") return plainSats(n) + " is lower than the smallest amount we allow for on-chain sends, which is " + fl + ". Every on-chain withdrawal pays a network fee that can be high and changes a lot from day to day, so on a small amount the fee could take a big part of it. Please type " + fl + " or more (we recommend much more). If you would rather send small amounts often, use an Ark payout address: it is almost free.";
  return plainSats(n) + " is lower than the smallest amount we allow, which is " + fl + ". Very small coins (under about " + plainSats(smallCoin) + ") can get stuck and fail to send for a while when the Ark server updates its software. So the server waits until at least " + fl + " has built up, then sends all of it in one go. Please type " + fl + " or more.";
}
function minWarn(n) {
  if (!(n > 0)) return "";
  if (n < minFloor) return floorWhy(minKind, n);
  if (minKind === "onchain" && n < minFloor * 4) return "That is low: each on-chain withdrawal pays a network fee that can be high and changes a lot. We recommend much more.";
  return "";
}
function minPreview() {
  var n = parseInt($("min-new").value, 10);
  $("min-usd").textContent = minWarn(n);
}
$("min-new").addEventListener("input", function () { clearTimeout(minTimer); $("min-usd").textContent = ""; minTimer = setTimeout(minPreview, 700); });
// (No preview on "change", for the same reason as the box above.)

function loadOrders() {
  api("GET", "/api/v1/invoices?" + pageQuery("orders")).then(function (list) {
    if (pageGone("orders", list.length, loadOrders)) return;
    var o = $("orders"); clear(o);
    list.slice(0, PAGE_SIZE.orders).forEach(function (i) {
      var money = i.fiat_amount ? i.fiat_currency + " " + i.fiat_amount : (FIAT ? fmtSats(i.amount_sats).replace(/^.*\(|\)$/g, "") : "");
      o.appendChild(prow(Number(i.amount_sats).toLocaleString("en-US") + " sats", (money ? money + " \u00b7 " : "") + when(i.created_at), i.status));
    });
    if (!list.length) o.appendChild(el("span", "No payments yet. Try one above to see your checkout.", "muted"));
    pagerFor(o, "orders", list.length, loadOrders);
  }).catch(function (e) { $("orders").textContent = e.message; });
}

// Both CSV buttons: fetch the file with the session, then save it under a dated name.
function downloadCsv(btnId, msgId, url, prefix) {
  var b = $(btnId); b.disabled = true; $(msgId).className = "msg hidden";
  fetch(url, { credentials: "same-origin" })
    .catch(function () { throw new Error("Can't reach your server right now. Try again in a minute."); })
    .then(function (r) {
      if (r.status === 401) { signedOut(); throw new Error("Please sign in again."); }
      if (!r.ok) throw new Error("The server could not make the file (error " + r.status + ").");
      return r.blob();
    })
    .then(function (blob) {
      var a = document.createElement("a"), url = URL.createObjectURL(blob), d = new Date();
      var pad = function (n) { return (n < 10 ? "0" : "") + n; };
      a.href = url; a.download = prefix + d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + ".csv";
      document.body.appendChild(a); a.click(); document.body.removeChild(a);
      setTimeout(function () { URL.revokeObjectURL(url); }, 10000);
      say(msgId, "Your file is downloading.");
    })
    .catch(function (e) { say(msgId, e.message, true); })
    .then(function () { b.disabled = false; });
}
$("csv-go").addEventListener("click", function () { downloadCsv("csv-go", "csv-msg", "/api/v1/invoices.csv", "ebp-payments-"); });
// Files for bookkeeping: the currency menu lists what payments were priced in.
var ACCT = { loaded: false, by: {} };
function acctNote() {
  var c = $("acct-cur").value || "", info = ACCT.by[c] || {};
  var est = Number(info.estimated) || 0, none = Number(info.not_valued) || 0;
  var t = "Each payment's value is the price it was made at. In QuickBooks or Xero, import the file into a bank account you keep for bitcoin payments.";
  if (est) t += " " + est + (est === 1 ? " payment was" : " payments were") + " not priced in " + c + " (made in sats, or priced in another currency), so " + (est === 1 ? "its value is" : "their values are") + " a good-faith estimate from the bitcoin price at about that time. " + (est === 1 ? "It is" : "They are") + " in the files, labelled \"estimated value: please check\". Please check " + (est === 1 ? "it" : "them") + " against your own records before you use the files for your books or taxes. Each one says in the file which price it used.";
  if (none) t += " " + none + (none === 1 ? " payment has" : " payments have") + " no bitcoin price on record within 3 days to estimate from. " + (none === 1 ? "It is" : "They are") + " still in the files, with the amount left blank and a note to look the price up for that date: please fill in " + (none === 1 ? "its value" : "their values") + " by hand.";
  $("acct-note").textContent = t;
}
function loadAcct() {
  if (ACCT.loaded) return;
  api("GET", "/api/v1/admin/exports/summary").then(function (s) {
    ACCT.loaded = true; ACCT.by = {};
    var sel = $("acct-cur"); clear(sel);
    var cur = s.currencies || [];
    if (!cur.length) cur = [{ code: "USD" }];
    cur.forEach(function (c) {
      var code = String(c.code); ACCT.by[code] = c;
      var o = document.createElement("option"); o.value = code; o.textContent = code; sel.appendChild(o);
    });
    try { var lang = navigator.language || ""; $("acct-dates").value = /^en-US/.test(lang) ? "us" : "intl"; } catch (e) {}
    acctNote();
  }).catch(function (e) { say("acct-msg", e.message, true); });
}
$("fold-acct").addEventListener("toggle", function () { if ($("fold-acct").open) loadAcct(); });
$("acct-cur").addEventListener("change", acctNote);
function acctDownload(btnId, kind, prefix) {
  var q = "?currency=" + encodeURIComponent($("acct-cur").value || "") + "&dates=" + encodeURIComponent($("acct-dates").value) +
    "&tz=" + encodeURIComponent(-new Date().getTimezoneOffset());
  if ($("acct-from").value) q += "&from=" + encodeURIComponent($("acct-from").value);
  if ($("acct-to").value) q += "&to=" + encodeURIComponent($("acct-to").value);
  var b = $(btnId); b.disabled = true; $("acct-msg").className = "msg hidden";
  fetch("/api/v1/admin/exports/" + kind + q, { credentials: "same-origin" })
    .catch(function () { throw new Error("Can't reach your server right now. Try again in a minute."); })
    .then(function (r) {
      if (r.status === 401) { signedOut(); throw new Error("Please sign in again."); }
      if (!r.ok) return r.json().catch(function () { return {}; }).then(function (j) { throw new Error((j.error && j.error.message) || ("The server could not make the file (error " + r.status + ").")); });
      var inc = r.headers.get("x-ebp-included"), est = Number(r.headers.get("x-ebp-estimated") || 0), none = Number(r.headers.get("x-ebp-without-price") || 0);
      return r.blob().then(function (blob) { return { blob: blob, inc: inc, est: est, none: none }; });
    })
    .then(function (x) {
      var a = document.createElement("a"), url = URL.createObjectURL(x.blob), d = new Date();
      var pad = function (n) { return (n < 10 ? "0" : "") + n; };
      a.href = url; a.download = prefix + ($("acct-cur").value || "").toLowerCase() + "-" + d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + ".csv";
      document.body.appendChild(a); a.click(); document.body.removeChild(a);
      setTimeout(function () { URL.revokeObjectURL(url); }, 10000);
      var msg = "Your file is downloading.";
      if (x.inc !== null) {
        msg += " " + x.inc + (x.inc === "1" ? " payment" : " payments") + " in it.";
        if (x.est) msg += " " + x.est + (x.est === 1 ? " of them has" : " of them have") + " an estimated value (a good-faith guess, labelled in the file): please check " + (x.est === 1 ? "it" : "them") + " against your own records.";
        if (x.none) msg += " " + x.none + (x.none === 1 ? " payment has" : " payments have") + " no bitcoin price on record within 3 days, so " + (x.none === 1 ? "its" : "their") + " amount is blank and the row says to look the price up: please fill " + (x.none === 1 ? "it" : "them") + " in by hand.";
      }
      say("acct-msg", msg);
    })
    .catch(function (e) { say("acct-msg", e.message, true); })
    .then(function () { b.disabled = false; });
}
// Get help: the doctor report. Shown here only; the owner copies it if they want.
$("doc-go").addEventListener("click", function () {
  var b = $("doc-go"); b.disabled = true; $("doc-msg").className = "msg hidden";
  fetch("/api/v1/admin/doctor", { credentials: "same-origin" })
    .catch(function () { throw new Error("Can't reach your server right now. Try again in a minute."); })
    .then(function (r) {
      if (r.status === 401) { signedOut(); throw new Error("Please sign in again."); }
      if (!r.ok) throw new Error("The server could not make the report (error " + r.status + ").");
      return r.text();
    })
    .then(function (t) {
      var ta = $("doc-text"); ta.value = t; ta.classList.remove("hidden"); $("doc-btns").classList.remove("hidden");
      say("doc-msg", "Here it is. Read it, then copy it into your message.");
    })
    .catch(function (e) { say("doc-msg", e.message, true); })
    .then(function () { b.disabled = false; });
});
$("doc-copy").addEventListener("click", function () {
  var t = $("doc-text").value;
  (navigator.clipboard ? navigator.clipboard.writeText(t) : Promise.reject())
    .then(function () { say("doc-msg", "Copied."); })
    .catch(function () { $("doc-text").select(); say("doc-msg", "Select the text and copy it (your browser did not allow copying here)."); });
});
$("doc-save").addEventListener("click", function () {
  var blob = new Blob([$("doc-text").value], { type: "text/plain" }), url = URL.createObjectURL(blob), a = document.createElement("a");
  var d = new Date(), pad = function (n) { return (n < 10 ? "0" : "") + n; };
  a.href = url; a.download = "ebp-doctor-report-" + d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + ".txt";
  document.body.appendChild(a); a.click(); document.body.removeChild(a);
  setTimeout(function () { URL.revokeObjectURL(url); }, 10000);
});
$("acct-qb").addEventListener("click", function () { acctDownload("acct-qb", "quickbooks.csv", "ebp-quickbooks-"); });
$("acct-xero").addEventListener("click", function () { acctDownload("acct-xero", "xero.csv", "ebp-xero-"); });
$("acct-month").addEventListener("click", function () { acctDownload("acct-month", "monthly.csv", "ebp-monthly-statement-"); });
$("tcsv-go").addEventListener("click", function () { downloadCsv("tcsv-go", "tcsv-msg", "/api/v1/admin/settlements.csv", "ebp-transfers-"); });

var ALERT_WHY = {
  invoice_closed: "money arrived for an order that was already paid or closed (the customer may have paid twice) \u2014 refund the extra or handle it by hand",
  invoice_expired: "money arrived after the payment window closed \u2014 fulfil the order by hand or refund",
  paid_after_expiry: "money arrived after the payment window closed \u2014 fulfil the order by hand or refund",
  topup_window_closed: "a top-up arrived too late to count toward the order \u2014 refund it or fulfil by hand",
  could_not_be_recorded: "money arrived for this order but could not be counted toward it, so the order was not marked paid. The money is in your wallet. Fulfil the order by hand or refund it",
  onchain_rail_disabled: "money arrived by regular (on-chain) Bitcoin, which this shop does not accept. It was not counted toward any order. Refund it or handle it by hand"
};

// The same reasons for an invoice made on the Invoices tab: no shop order to fulfil.
var INV_ALERT_WHY = {
  paid_after_expiry: "this invoice was paid after its 24 hours ran out. The money is in your wallet and the invoice shows it. If you are happy with it, mark it handled; if not, refund your customer",
  invoice_expired: "this invoice was paid after its 24 hours ran out. The money is in your wallet and the invoice shows it. If you are happy with it, mark it handled; if not, refund your customer",
  invoice_closed: "money arrived for an invoice that was already paid or cancelled (your customer may have paid twice). The money is in your wallet and the invoice shows it. Refund the extra or mark it handled",
  topup_window_closed: "the rest of a part-paid invoice arrived too late to count. The money is in your wallet and the invoice shows it. If you are happy with it, mark it handled",
  could_not_be_recorded: "money arrived for this invoice but could not be counted toward it. The money is in your wallet and the invoice shows it. Mark it handled once you have sorted it out with your customer"
};

// Money at an address of this server that belongs to no invoice or order.
var OTHER_WHY = {
  exit_fees: "You sent this to the address shown for the emergency withdrawal's fee money. It stays on the server to pay network fees; nothing to do",
  unknown_address: "This arrived at an address of your server that belongs to no invoice or order, for example a payment to an old address after a restore, or money someone sent you directly. It is in your wallet and was not counted toward anything. If you know where it came from, mark it handled"
};

function loadAlerts() {
  api("GET", "/api/v1/unmatched-payments").then(function (list) {
    var u = $("unmatched"); clear(u);
    list.forEach(function (p) {
      var c = el("div", "", "card");
      c.appendChild(row(fmtSats(p.amount_sats) + " · " + ({ ark: "Ark", onchain: "regular Bitcoin", lightning: "Lightning" }[p.rail] || p.rail), p.resolved_at ? "handled" : "open", p.resolved_at ? "ok" : "bad"));
      if (p.source === "none") {
        c.appendChild(el("div", p.reason === "exit_fees" ? "Fee money for the emergency withdrawal" : "Money from elsewhere", "pd"));
        c.appendChild(el("div", (OTHER_WHY[p.reason] || String(p.reason).replace(/_/g, " ")) + " · " + when(p.detected_at), "muted"));
      } else if (p.source === "manual") {
        c.appendChild(el("div", "Invoice " + (p.invoice_number || "") + (p.customer_name ? " · " + p.customer_name : ""), "pd"));
        c.appendChild(el("div", "Why: " + (INV_ALERT_WHY[p.reason] || ALERT_WHY[p.reason] || String(p.reason).replace(/_/g, " ")) + " · " + when(p.detected_at), "muted"));
      } else {
        c.appendChild(el("div", "Why: " + (ALERT_WHY[p.reason] || String(p.reason).replace(/_/g, " ")) + " · " + when(p.detected_at) + (p.order_id ? " · order " + p.order_id : ""), "muted"));
      }
      if (!p.resolved_at) {
        var b = el("button", "Mark as handled", "small"); b.type = "button"; b.style.marginTop = "8px";
        b.addEventListener("click", function () { b.disabled = true; api("POST", "/api/v1/unmatched-payments/" + encodeURIComponent(p.id) + "/resolve", {}).then(loadAlerts).catch(function (e) { b.textContent = e.message; }); });
        c.appendChild(b);
      }
      u.appendChild(c);
    });
    if (!list.length) u.appendChild(el("div", "Nothing here — good.", "card muted"));
  }).catch(function (e) { $("unmatched").textContent = e.message; });
}

function loadDeliveries() {
  api("GET", "/api/v1/webhook-deliveries?" + pageQuery("deliveries")).then(function (list) {
    if (pageGone("deliveries", list.length, loadDeliveries)) return;
    var d = $("deliveries"); clear(d);
    list.slice(0, PAGE_SIZE.deliveries).forEach(function (x) {
      var r = row(x.event + " · " + when(x.created_at), x.status, x.status === "delivered" ? "ok" : x.status === "failed" ? "bad" : "");
      if (x.status === "failed" || x.status === "delivered") {
        var b = el("button", "Resend", "small"); b.type = "button"; b.style.marginLeft = "8px";
        b.addEventListener("click", function () {
          b.disabled = true;
          api("POST", "/api/v1/webhook-deliveries/" + encodeURIComponent(x.id) + "/resend", {}).then(function () {
            say("deliveries-msg", "Queued. It will be sent to your shop again within a few seconds.");
            loadDeliveries();
          }).catch(function (e) { b.disabled = false; say("deliveries-msg", "Could not queue it: " + e.message, true); });
        });
        r.appendChild(b);
      }
      d.appendChild(r);
    });
    if (!list.length) d.appendChild(el("span", "No notifications sent yet.", "muted"));
    pagerFor(d, "deliveries", list.length, loadDeliveries);
  }).catch(function (e) { $("deliveries").textContent = e.message; });
}

function hook(body, doneMsg) {
  api("PUT", "/api/v1/stores/webhook", body).then(function (r) {
    say("hook-msg", doneMsg);
    var box = $("hook-secret-box");
    if (r && r.webhook_secret) { $("hook-secret").textContent = r.webhook_secret; box.classList.remove("hidden"); } else box.classList.add("hidden");
  }).catch(function (e) { say("hook-msg", e.message, true); });
}
$("hook-save").addEventListener("click", function () { var u = $("hook-url").value.trim(); if (!u) return say("hook-msg", "Enter your shop's webhook address first.", true); hook({ url: u }, "Saved."); });
$("hook-rotate").addEventListener("click", function () {
  var u = $("hook-url").value.trim(); if (!u) return say("hook-msg", "Enter the webhook address first.", true);
  askConfirm({ title: "Make a new signing secret?", body: "The current secret stops working immediately. Your WooCommerce site (a different website from this admin page) will not hear about payments until the new secret is pasted into its Bitcoin settings.", cancel: "Keep current", ok: "Make new secret" })
    .then(function (yes) { if (yes) hook({ url: u, rotate_secret: true }, "New secret made. Update your shop with it."); });
});
$("hook-off").addEventListener("click", function () {
  askConfirm({ title: "Turn off payment notifications?", body: "This payment server will stop telling your WooCommerce site (a different website from this admin page) when a payment arrives, so paid orders there will stay unpaid until you save the address again.", cancel: "Keep on", ok: "Turn off" })
    .then(function (yes) { if (yes) hook({ url: null }, "Notifications turned off."); });
});

$("hook-test").addEventListener("click", function () {
  var btn = $("hook-test"); btn.disabled = true;
  say("test-msg", "Sending…");
  api("POST", "/api/v1/stores/webhook/test", {}).then(function () {
    var tries = 0;
    (function check() {
      api("GET", "/api/v1/webhook-deliveries?limit=10").then(function (list) {
        var t = null;
        for (var i = 0; i < list.length; i++) if (list[i].event === "webhook.test") { t = list[i]; break; }
        if (t && t.status === "delivered") { say("test-msg", "Your shop received the test. You're connected."); btn.disabled = false; loadDeliveries(); return; }
        if (t && t.status === "failed") { say("test-msg", "Your shop did not accept it" + (t.last_error ? " (" + String(t.last_error).slice(0, 120) + ")" : "") + ". Check the address and the signing secret.", true); btn.disabled = false; loadDeliveries(); return; }
        if (++tries > 15) { say("test-msg", "No answer yet. It keeps retrying; see the delivery log below.", true); btn.disabled = false; loadDeliveries(); return; }
        if (t && t.attempts > 0 && t.last_error) say("test-msg", "Not there yet, retrying… (" + String(t.last_error).slice(0, 80) + ")", true);
        setTimeout(check, 2000);
      }).catch(function (e) { say("test-msg", e.message, true); btn.disabled = false; });
    })();
  }).catch(function (e) { say("test-msg", e.message, true); btn.disabled = false; });
});

$("rotate").addEventListener("click", function () {
  askConfirm({ title: "Make a new API key?", body: "The current key stops working immediately, so your WooCommerce site (a different website from this admin page) cannot take payments until the new key is pasted into its Bitcoin settings. The new key is shown only once.", cancel: "Keep current", ok: "Make new key" }).then(function (yes) {
    if (!yes) return;
    api("POST", "/api/v1/stores/rotate-key", {}).then(function (r) {
      $("newkey").textContent = r.api_key || ""; $("key-box").classList.remove("hidden"); say("rotate-msg", "Done. Copy the key now — it can't be shown again.");
    }).catch(function (e) { say("rotate-msg", e.message, true); });
  });
});

$("pw-save").addEventListener("click", function () {
  api("POST", "/admin/password", { current: $("pw-cur").value, "new": $("pw-new").value, code: $("pw-code").value }).then(function () {
    $("pw-cur").value = ""; $("pw-new").value = ""; pwChanged = true; signedOut();
  }).catch(function (e) { say("pw-msg", e.message, true); });
});

$("bk-go").addEventListener("click", function () {
  var btn = $("bk-go"); btn.disabled = true; say("bk-msg", "Preparing your backup… this can take a few seconds.");
  var included = false;
  fetch("/admin/backup", { method: "POST", credentials: "same-origin",
    headers: { "content-type": "application/json", "x-ebp-csrf": csrf },
    body: JSON.stringify({ admin_password: $("bk-admin").value, code: $("bk-code").value }) })
    .then(function (r) {
      if (!r.ok) return r.text().then(function (t) {
        var j = null; try { j = JSON.parse(t); } catch (e) {}
        if (r.status === 401) { signedOut(); throw new Error("Please sign in again."); }
        throw new Error((j && j.error && j.error.message) || (j && j.message) || ("Backup failed (" + r.status + ")"));
      });
      included = r.headers.get("x-ebp-wallet-included") === "true";
      // Named by this computer's own clock, like the spreadsheet downloads: a readable day and time.
      var d = new Date(), pad = function (n) { return (n < 10 ? "0" : "") + n; };
      var when = d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + "-" + pad(d.getHours()) + pad(d.getMinutes());
      return r.blob().then(function (b) { return { blob: b, name: "ebp-backup-" + when + ".ebpbackup" }; });
    })
    .then(function (f) {
      var a = document.createElement("a");
      a.href = URL.createObjectURL(f.blob); a.download = f.name;
      document.body.appendChild(a); a.click(); a.remove();
      setTimeout(function () { URL.revokeObjectURL(a.href); }, 10000);
      $("bk-admin").value = ""; $("bk-code").value = "";
      say("bk-msg", "Saved as " + f.name + ". " + (included ? "It includes your wallet files." : "Your wallet runs outside this app, so its files are NOT inside; your recovery words are its backup.") + " Keep it somewhere safe, away from this server.");
    })
    .catch(function (e) { say("bk-msg", e.message, true); })
    .then(function () { btn.disabled = false; resetPkInputs(); });
});

$("ck-go").addEventListener("click", function () {
  var f = $("ck-file").files[0], pw = $("ck-pw").value;
  if (!f) { say("ck-msg", "Choose the backup file first.", true); return; }
  if (!pw) { say("ck-msg", "Type the password for that backup.", true); return; }
  var btn = $("ck-go"); btn.disabled = true; say("ck-msg", "Opening the backup\u2026 this can take a few seconds.");
  var pwBytes = new TextEncoder().encode(pw);
  var head = new Uint8Array(4); new DataView(head.buffer).setUint32(0, pwBytes.length, false);
  fetch("/admin/backup/check", { method: "POST", credentials: "same-origin",
    headers: { "content-type": "application/octet-stream", "x-ebp-csrf": csrf },
    body: new Blob([head, pwBytes, f]) })
    .then(function (r) {
      return r.text().then(function (t) {
        var j = null; try { j = JSON.parse(t); } catch (e) {}
        if (r.status === 401) { signedOut(); throw new Error("Please sign in again."); }
        if (r.status === 413) throw new Error("That file is too large to be one of this app\u2019s backups.");
        if (!r.ok) throw new Error((j && j.error && j.error.message) || (j && j.message) || ("Check failed (" + r.status + ")"));
        return j;
      });
    })
    .then(function (j) {
      $("ck-pw").value = "";
      var holds = [j.has_database ? "your order history and settings" : null, j.has_key ? "the key that protects them" : null, j.wallet_included ? "your wallet files" : null].filter(Boolean).join(", ");
      say("ck-msg", "This backup is good. It opens and holds " + j.file_count + " files: " + holds + "." + (j.wallet_included ? "" : " Your wallet runs outside this app, so its files are not inside; your recovery words are its backup."));
    })
    .catch(function (e) { say("ck-msg", e.message, true); })
    .then(function () { btn.disabled = false; });
});

// What "Move my money now" tells the owner. Money that could not be part of the send is named
// with its amount and the reason, so it never looks like part of the till went missing.
function sweepMessage(r) {
  var why = { renewing: " are being renewed by the Ark server and are locked for now.", collecting: " from a Lightning payment is still being collected.", confirming: " is waiting for network confirmations." };
  var rest = (r.held_back || []).filter(function (h) { return why[h.kind] && Number(h.sats) > 0; }).map(function (h) { return fmtSats(h.sats) + why[h.kind]; });
  var tail = rest.length ? " " + rest.join(" ") + " Try again in a few minutes to move the rest." : "";
  if (r.swept_sats) return "Sent " + fmtSats(r.swept_sats) + " to your payout address. It can take a few minutes to arrive." + (rest.length ? " Not included:" + tail : "");
  if (rest.length) return "Nothing could be moved right now." + tail;
  return r.note || "Nothing to move right now.";
}
$("sweep-go").addEventListener("click", function () {
  askConfirm({ title: "Move your money now?", body: "Everything in the till is sent to your payout address now.", cancel: "Not now", ok: "Move it", danger: false }).then(function (yes) {
    if (!yes) return;
    $("sweep-go").disabled = true;
    api("POST", "/admin/sweep", {}).then(function (r) {
      say("sweep-msg", sweepMessage(r));
    }).catch(function (e) { say("sweep-msg", e.message, true); }).then(function () { $("sweep-go").disabled = false; });
  });
});

function loadPayout() {
  api("GET", "/api/v1/payout").then(function (p) {
    // Where it goes now: a type pill and the address in groups of four (easier to check
    // against your wallet). The groups are spaced by style only, so a copy has no spaces.
    var pillTxt = { ark: "Ark", onchain: "On-chain" }, kp = $("po-kind-pill"), now = $("po-now");
    clear(now);
    if (p.address) {
      String(p.address).match(/.{1,4}/g).forEach(function (g) { now.appendChild(el("span", g, "chunk")); });
      kp.textContent = pillTxt[p.kind] || p.kind; kp.classList.remove("hidden");
    } else {
      now.textContent = "No payout address yet. Money stays on this server until you add one.";
      kp.classList.add("hidden");
    }
    PO.live = !!p.live;
    renderPoKinds();
    $("sweep-box").classList.toggle("hidden", !p.address);
    $("min-box").classList.toggle("hidden", !p.address);
    $("fold-when").classList.toggle("hidden", !p.address);
    if (p.address) {
      minKind = p.kind === "onchain" ? "onchain" : "ark";
      minFloor = p.sweep_min_floor_sats || 1500;
      smallCoin = p.small_coin_sats || 1300;
      exitMin = p.exit_min_sats || 50000;
      var sm = p.sweep_min_sats || minFloor;
      $("min-sub").textContent = "The server sends your money on once the till holds " + fmtSats(sm) + (p.sweep_min_is_custom ? " (your setting)." : ".");
      $("min-now").textContent = "The server sends all of the money in the till to your payout address once it holds at least " + fmtSats(sm) + (p.sweep_min_is_custom ? " (your setting)" : " (the default, which is also the lowest we allow)") + ". Changing it needs your admin password and takes effect right away; it cannot send money anywhere new.";
      $("min-why").textContent = minKind === "onchain"
        ? "We recommend much more than the lowest amount: every on-chain withdrawal pays a network fee that can be high and changes a lot from day to day, so fewer, bigger withdrawals cost far less. It is your decision. If you expect small amounts, an Ark payout address is almost free to send to."
        : plainSats(minFloor) + " is the lowest to ensure reliability.";
      $("min-new").min = String(minFloor);
      $("min-reset").classList.toggle("hidden", !p.sweep_min_is_custom);
      $("sweep-small").textContent = smallCoin.toLocaleString("en-US");
    }
    var pend = p.pending_address;
    $("po-pending").classList.toggle("hidden", !pend);
    $("po-cancel-box").classList.toggle("hidden", !pend);
    if (pend) { var m = $("po-pending"); m.className = "msg bad"; m.textContent = "A change to " + pend + " takes effect " + when(p.pending_effective_at * 1000) + ". Until then the current address is used."; }
    $("po-form").classList.toggle("hidden", !!p.set_by_server_config);
    if (p.set_by_server_config) $("po-now").textContent += " (set in the server's configuration; change it there)";
  }).catch(function (e) { $("po-now").textContent = e.message; });
}
// Step 1 of the payout form: two cards, Ark or on-chain. Pasting an address picks the
// matching card by itself, so the card shown can never disagree with the address.
var PO = { kind: "ark", live: false };
function poKindOf(addr) {
  var a = String(addr || "").trim().toLowerCase();
  if (/^t?ark1/.test(a)) return "ark";
  if (/^(bc1|tb1|bcrt1)/.test(a) || /^[123mn][1-9a-hj-np-z]{25,34}$/i.test(String(addr || "").trim())) return "onchain";
  return "";
}
function renderPoKinds() {
  var box = $("po-kinds"); clear(box);
  var cards = [
    ["ark", "Ark", "Recommended", ["Instant and almost free.", "Only a little is kept on this server.", PO.live ? "Needs an Ark wallet set to ark.second.tech, such as Noah or Ark\u00e9." : "On this play-money server: an Ark wallet on signet."]],
    ["onchain", "On-chain Bitcoin", "", ["Works with any Bitcoin wallet.", "Waits for network fees to be low; each send is at least 50,000 sats.", "Every payout goes to this same address, so outsiders can link your payouts together (a privacy trade-off)."]]
  ];
  cards.forEach(function (c) {
    var on = PO.kind === c[0], b = el("button", "", "po-kind" + (on ? " on" : ""));
    b.type = "button"; b.setAttribute("role", "radio"); b.setAttribute("aria-checked", on ? "true" : "false"); b.id = "po-kind-" + c[0];
    var t = el("span", "", "pk-title"); t.appendChild(el("span", "", "pk-tick")); t.appendChild(document.createTextNode(c[1]));
    if (c[2]) t.appendChild(el("span", c[2], "pk-rec"));
    b.appendChild(t);
    var ul = el("ul", "", "pk-list"); c[3].forEach(function (x) { ul.appendChild(el("li", x)); }); b.appendChild(ul);
    b.addEventListener("click", function () { PO.kind = c[0]; $("po-switched").className = "msg hidden"; renderPoKinds(); });
    box.appendChild(b);
  });
  var ex = PO.kind === "ark" ? (PO.live ? "ark1" : "tark1") : (PO.live ? "bc1 (older wallets: 1 or 3)" : "tb1");
  $("po-addr-label").textContent = PO.kind === "ark" ? "Your Ark address" : "Your Bitcoin address";
  $("po-addr").placeholder = PO.kind === "ark" ? (PO.live ? "ark1\u2026" : "tark1\u2026") : (PO.live ? "bc1\u2026" : "tb1\u2026");
  $("po-hint").textContent = "It starts with " + ex + ". Use a wallet you control, not an exchange deposit address.";
}
$("po-addr").addEventListener("input", function () {
  var k = poKindOf($("po-addr").value), m = $("po-switched");
  if (k && k !== PO.kind) {
    PO.kind = k; renderPoKinds();
    m.textContent = k === "ark" ? "This is an Ark address, so Ark is now selected." : "This is an on-chain Bitcoin address, so On-chain Bitcoin is now selected.";
    m.className = "msg warn";
  } else if (!k) { m.className = "msg hidden"; }
});
$("po-go").addEventListener("click", function () {
  var b = $("po-go"); b.disabled = true;
  api("POST", "/admin/payout", { address: $("po-addr").value, admin_password: $("po-pw").value, code: $("po-code").value }).then(function (r) {
    $("po-addr").value = ""; $("po-pw").value = ""; $("po-code").value = ""; $("po-switched").className = "msg hidden";
    say("po-msg", r.applied_now ? "Saved. Payouts now go to the new address." : "Saved. For safety it takes effect in about " + r.change_delay_hours + " hours; you can cancel until then. If you are having any issues, you can also use \"Pause new payments\" above.");
    loadPayout();
  }).catch(function (e) { say("po-msg", e.message, true); }).then(function () { b.disabled = false; });
});
function saveMin(value, btn) {
  btn.disabled = true;
  api("POST", "/admin/payout/min", { kind: minKind, min_sats: value, admin_password: $("min-pw").value, code: $("min-code").value }).then(function (r) {
    $("min-new").value = ""; $("min-usd").textContent = ""; $("min-pw").value = ""; $("min-code").value = "";
    say("min-msg", value === null ? "Saved. Back to the default: " + plainSats(r.sweep_min_floor_sats) + "." : "Saved. The server now sends everything once the till holds at least " + plainSats(r.sweep_min_sats) + "." + (minWarn(value) ? " " + minWarn(value) : ""));
    loadPayout();
  }).catch(function (e) { say("min-msg", e.message, true); }).then(function () { btn.disabled = false; });
}
$("min-go").addEventListener("click", function () {
  clearTimeout(minTimer);
  var raw = $("min-new").value.trim();
  var n = Number(raw);
  if (!raw || !Number.isInteger(n) || n < 1) { say("min-msg", "Type a whole number of sats, for example " + (minKind === "onchain" ? "100000" : "3000") + ".", true); return; }
  if (n < minFloor) { say("min-msg", floorWhy(minKind, n), true); return; }
  saveMin(n, $("min-go"));
});
$("min-reset").addEventListener("click", function () { saveMin(null, $("min-reset")); });
$("po-cancel").addEventListener("click", function () {
  api("POST", "/admin/payout/cancel", {}).then(function () { say("po-msg", "Cancelled. Nothing changed."); loadPayout(); }).catch(function (e) { say("po-msg", e.message, true); });
});

// ---- Pause new payments (added because of the PHP2Shell bugs that can take over a PHP shop; see docs/dev/SHOP_COMPROMISE.md) ----
// Counts the owner's own pause/resume clicks, so a slower, older answer from the
// start-up session check can never overwrite what they just did.
var pauseClicks = 0;
function setPaused(p, btn, code, msgEl) {
  if (btn) btn.disabled = true;
  pauseClicks++;
  api("POST", "/admin/pause", { paused: p, code: code || "" }).then(function () { paused = p; renderPause(); })
    .catch(function (e) {
      if (msgEl) { msgEl.className = "msg bad"; msgEl.textContent = e.message; } else say("pause-msg", e.message, true);
      if (btn) btn.disabled = false;
    });
}
// The Resume button, with a code box that shows only while two-step sign-in is on.
// (Pausing never asks for a code: it is the emergency button.)
function resumeRow() {
  var w = el("div");
  var cw = el("div"); cw.className = "needcode" + (twofaOn ? "" : " hidden");
  var lab = el("label", "Code from your authenticator app"); var inp = document.createElement("input");
  inp.type = "text"; inp.inputMode = "numeric"; inp.autocomplete = "off"; inp.placeholder = "6 digits";
  inp.id = "resume-code-" + (++resumeBoxes); lab.setAttribute("for", inp.id);
  cw.appendChild(lab); cw.appendChild(inp); w.appendChild(cw);
  var msg = el("p", "", "msg hidden");
  var b = el("div", "", "btns");
  b.appendChild(button("Resume payments", function (btn) { msg.className = "msg hidden"; setPaused(false, btn, inp.value, msg); }, "primary"));
  w.appendChild(b); w.appendChild(msg);
  return w;
}
var resumeBoxes = 0;
function renderPause() {
  var box = $("pause-card"), top = $("paused-card"); clear(box); clear(top);
  top.classList.toggle("hidden", !paused);
  if (paused) {
    top.appendChild(el("strong", "New Bitcoin payments are paused", "bad"));
    top.appendChild(el("p", "Customers can't start a new Bitcoin payment. Payments already started still finish.", "muted"));
    top.appendChild(resumeRow());
    box.appendChild(el("p", "Paused. Customers can't start new Bitcoin payments; ones already started still finish.", "muted"));
    box.appendChild(resumeRow());
  } else {
    box.appendChild(el("p", "Bitcoin payments are on. If you think your shop was hacked, or something looks wrong, pause here first: customers can't start a new Bitcoin payment (ones already started still finish). You can resume any time.", "muted"));
    var pb = el("div", "", "btns"); pb.appendChild(button("Pause new payments", function (b) { setPaused(true, b); })); box.appendChild(pb);
  }
  var m = el("p", "", "msg hidden"); m.id = "pause-msg"; box.appendChild(m);
}

// ---- Limit the shop's key to the shop's address ----
function loadKeylock() {
  api("POST", "/admin/keylock/status", {}).then(showKeylock).catch(function () {});
}
function showKeylock(r) {
  if (document.activeElement !== $("kl-addr")) $("kl-addr").value = (r.addresses || []).join(", ");
  var b = $("kl-blocked");
  if (r.last_blocked_address) { b.textContent = "A request with your shop key from " + r.last_blocked_address + " (" + when(r.last_blocked_at * 1000) + ") was refused. If that is your shop, add this address."; b.classList.remove("hidden"); }
  else b.classList.add("hidden");
}
$("kl-save").addEventListener("click", function () {
  var btn = $("kl-save"); btn.disabled = true;
  api("POST", "/admin/keylock/save", { addresses: $("kl-addr").value, code: $("kl-code").value }).then(function (r) {
    $("kl-code").value = "";
    showKeylock(r);
    say("kl-msg", (r.addresses || []).length ? "Saved. Only these addresses can use your shop's key. Test your shop checkout now." : "Saved. No limit: the key works from anywhere.");
  }).catch(function (e) { say("kl-msg", e.message, true); }).then(function () { btn.disabled = false; });
});

// ---- Two-step sign-in ----
function applyTwofa(on, declined) {
  twofaOn = on; twofaDeclined = declined;
  var f = document.querySelectorAll(".needcode");
  for (var i = 0; i < f.length; i++) f[i].classList.toggle("hidden", !on);
}
function loadTwofa() {
  var clicksAtStart = pauseClicks;
  fetch("/admin/session", { credentials: "same-origin" }).then(function (r) { return r.json(); }).then(function (s) {
    applyTwofa(!!s.twofa, !!s.twofa_declined);
    passkeysOn = !!s.passkeys; decoratePasskeyInputs();
    if (clicksAtStart === pauseClicks) { paused = !!s.paused; renderPause(); }
    renderPrompt();
    if (!twofaBusy) renderTwofaCard();
  }).catch(function () {});
}
var twofaBusy = false;
function field(id, label, type, ph) {
  var w = el("div");
  var l = el("label", label); l.setAttribute("for", id); w.appendChild(l);
  var i = document.createElement("input"); i.id = id; i.type = type || "text"; i.autocomplete = "off"; i.spellcheck = false;
  if (type === "tel") { i.inputMode = "numeric"; i.autocomplete = "one-time-code"; }
  if (ph) i.placeholder = ph;
  w.appendChild(i); return w;
}
function button(text, fn, cls) { var b = el("button", text); b.type = "button"; if (cls) b.className = cls; b.addEventListener("click", function () { fn(b); }); return b; }
var LESS_SECURE = "Password only is less secure: anyone who learns your password can sign in and change where your money goes. You can turn on two-step sign-in any time in Settings.";

// Opens the two-step sign-in form in Settings (used by every "Turn on" button below).
function goTurnOnTwofa() { show("set"); openFold("twofa-card"); startTwofaForm(); $("twofa-card").scrollIntoView(); }

function renderPrompt() {
  var box = $("twofa-prompt"); clear(box);
  if (twofaOn || !csrf) { box.classList.add("hidden"); return; }
  if (twofaDeclined) {
    // They chose "password only" once. On a real-money server the reminder stays on Home, calm and
    // without a Skip button: it only goes away when two-step sign-in is on. Test servers are left alone.
    if (EBP_MODE !== "live") { box.classList.add("hidden"); return; }
    box.classList.remove("hidden");
    box.appendChild(el("strong", "Only your password protects this server"));
    box.appendChild(el("p", "This server holds real money. Anyone who learns your password can sign in here (a changed payout address still waits 24 hours before it takes effect). Two-step sign-in adds a 6-digit code from an app on your phone. It takes about two minutes.", "muted"));
    var rb = el("div", "", "btns");
    rb.appendChild(button("Turn on two-step sign-in", goTurnOnTwofa, "primary"));
    box.appendChild(rb);
    return;
  }
  box.classList.remove("hidden");
  box.appendChild(el("strong", "Add a second lock to your account"));
  box.appendChild(el("p", "Right now only your password protects this page. With two-step sign-in you also type a 6-digit code from an app on your phone, so someone who finds out your password still can't get in or change where your money goes. It takes about two minutes.", "muted"));
  var btns = el("div", "", "btns");
  btns.appendChild(button("Turn on (recommended)", goTurnOnTwofa, "primary"));
  btns.appendChild(button("Skip, use password only", function () {
    clear(box);
    box.appendChild(el("strong", "Use password only?"));
    var w = el("p", LESS_SECURE, "muted warnbox"); box.appendChild(w);
    var b2 = el("div", "", "btns");
    b2.appendChild(button("Turn on instead (recommended)", goTurnOnTwofa, "primary"));
    b2.appendChild(button("Skip anyway", function (b) {
      b.disabled = true;
      api("POST", "/admin/2fa/skip", {}).then(function () { applyTwofa(false, true); renderPrompt(); renderTwofaCard(); }).catch(function (e) { b.disabled = false; w.textContent = e.message; });
    }));
    box.appendChild(b2);
  }));
  box.appendChild(btns);
}

function renderTwofaCard() {
  var box = $("twofa-card"); clear(box);
  if (twofaOn) {
    box.appendChild(el("p", "On. Signing in needs your password and a second step: a 6-digit code from your authenticator app, or a passkey if you add one below. Changing your payout address, password or downloading a backup asks for it too.", "muted"));
    box.appendChild(el("p", "What is the difference? An app code is 6 numbers your phone app makes every 30 seconds, and you type them in. A passkey is a saved key in your password manager, phone or security key, and you approve it with a tap or a fingerprint instead of typing. Either one, together with your password, is two-step sign-in. Your backup codes work for both.", "muted"));
    box.appendChild(el("strong", "Authenticator app code"));
    var left = el("p", "", "muted"); box.appendChild(left);
    var passkeyNote = el("p", "", "muted hidden"); box.appendChild(passkeyNote);
    api("POST", "/admin/2fa/status", {}).then(function (s) {
      left.textContent = "Backup codes left: " + s.recovery_left + " of 10.";
      if (s.passkeys > 0) { passkeyNote.textContent = "To turn the app code off, first turn off your passkeys below: passkeys need it."; passkeyNote.classList.remove("hidden"); }
    }).catch(function () {});
    var out = el("div"); box.appendChild(out);
    var reveal = el("div", "", "btns");
    box.appendChild(reveal).appendChild(button("Turn off app code", function () {
      // The form below has its own confirm button, so this one goes away (a second
      // button next to it looked like two ways to do the same thing).
      reveal.classList.add("hidden");
      clear(out);
      out.appendChild(el("p", "This stops asking for the 6-digit code. If you have passkeys, turn those off first. With nothing left, anyone who learns your password can sign in and change where your money goes.", "muted warnbox"));
      out.appendChild(field("tf-off-pw", "Admin password", "password"));
      out.appendChild(field("tf-off-code", "Code from your authenticator app (or a backup code)", "tel", "6 digits"));
      var b = el("div", "", "btns");
      b.appendChild(button("Turn off app code", function (btn) {
        btn.disabled = true;
        api("POST", "/admin/2fa/disable", { admin_password: $("tf-off-pw").value, code: $("tf-off-code").value })
          .then(function () { applyTwofa(false, true); renderPrompt(); renderTwofaCard(); })
          .catch(function (e) { say("tf-msg", e.message, true); btn.disabled = false; });
      }));
      b.appendChild(button("Cancel", function () { renderTwofaCard(); }));
      out.appendChild(b);
      var m = el("p", "", "msg hidden"); m.id = "tf-msg"; out.appendChild(m);
    }));
    var pk = el("div", "", "passkeys"); pk.id = "pk-box"; box.appendChild(pk);
    loadPasskeys();
    return;
  }
  box.appendChild(el("p", twofaDeclined ? "Off (password only). Anyone who learns your password can sign in. Turn it on to also require a 6-digit code from an app on your phone." : "Off. Turn it on to also require a 6-digit code from an app on your phone when you sign in.", "muted"));
  box.appendChild(el("p", "Passkeys (a tap or fingerprint instead of typing a code) can be added once the app code is on.", "muted"));
  box.appendChild(el("div", "", "btns")).appendChild(button("Turn on", startTwofaForm, "primary"));
}

// ---- Passkeys (beta) ----
function passkeysCanSignIn() { return !!(window.PublicKeyCredential && navigator.credentials && navigator.credentials.get); }
function requestOptions(o) {
  return { publicKey: {
    challenge: b64uToBuf(o.challenge), rpId: o.rpId, timeout: o.timeout, userVerification: o.userVerification,
    allowCredentials: (o.allowCredentials || []).map(function (c) { return { type: c.type, id: b64uToBuf(c.id) }; })
  } };
}
function assertionBody(challenge, cred) {
  return {
    challenge: challenge, id: cred.id,
    client_data_json: bufToB64u(cred.response.clientDataJSON),
    authenticator_data: bufToB64u(cred.response.authenticatorData),
    signature: bufToB64u(cred.response.signature)
  };
}
function passkeyUseErrorText(e) {
  var n = e && e.name;
  if (n === "NotAllowedError") return "The passkey was cancelled or timed out. You can try again, or type your app code instead.";
  return (e && e.message) || "That did not work.";
}
// Sign in: the password was right, now the passkey instead of a code.
$("login-pk-btn").addEventListener("click", function () {
  var o = loginPasskey; if (!o) return;
  var m = $("login-err"); m.classList.add("hidden");
  var btn = $("login-pk-btn"); btn.disabled = true;
  navigator.credentials.get(requestOptions(o)).then(function (cred) {
    return api("POST", "/admin/login/passkey", assertionBody(o.challenge, cred));
  }).then(function (r) {
    $("pw").value = ""; $("code").value = ""; $("code-box").classList.add("hidden"); $("login-pk").classList.add("hidden"); loginPasskey = null; signedIn(r.csrf);
  }).catch(function (e) {
    m.textContent = passkeyUseErrorText(e) + (/expired/i.test(e && e.message || "") ? " Press Sign in again to start over." : "");
    m.classList.remove("hidden");
  }).then(function () { btn.disabled = false; });
});
// Approve one action: a "Use a passkey instead" button under every code box. A good
// touch fills the box with a one-use ticket (shown as dots), which the action's own
// request sends in place of a code. It is wiped after any request that carried a code.
function pkSpecialInputs() { return document.querySelectorAll('input[id$="-code"]:not(#tf-code), input[id^="resume-code-"]'); }
// Back to a normal code box: drops a passkey approval, so an app code (or a backup code) can be typed.
function pkShowCodeBox(inp, clearValue) {
  if (clearValue) inp.value = "";
  delete inp.dataset.pk; inp.type = inp.dataset.pkType || "text";
  var w = inp.nextElementSibling;
  if (w && w.classList.contains("pkuse")) {
    var n = w.querySelector(".pknote"), s = w.querySelector(".pkswitch");
    if (n) { n.textContent = ""; n.classList.add("hidden"); }
    if (s) s.classList.add("hidden");
  }
}
function resetPkInputs() {
  var all = document.querySelectorAll("input[data-pk]");
  for (var i = 0; i < all.length; i++) pkShowCodeBox(all[i], true);
  var notes = document.querySelectorAll(".pkuse .pknote");
  for (var j = 0; j < notes.length; j++) { notes[j].textContent = ""; notes[j].classList.add("hidden"); }
  var sw = document.querySelectorAll(".pkuse .pkswitch");
  for (var k = 0; k < sw.length; k++) sw[k].classList.add("hidden");
}
function decoratePasskeyInputs() {
  var inputs = pkSpecialInputs();
  if (!passkeysOn || !passkeysCanSignIn()) {
    var gone = document.querySelectorAll(".pkuse");
    for (var g = 0; g < gone.length; g++) gone[g].remove();
    return;
  }
  for (var i = 0; i < inputs.length; i++) {
    var inp = inputs[i];
    if (inp.nextElementSibling && inp.nextElementSibling.classList.contains("pkuse")) continue;
    var wrap = el("div", "", "pkuse"), note = el("p", "", "muted pknote hidden");
    var back = button("Use an app code instead", (function (box) { return function () { pkShowCodeBox(box, true); box.focus(); }; })(inp), "small pkswitch hidden");
    wrap.appendChild(button("Use a passkey instead", pkApprove(inp, note, back), "small"));
    wrap.appendChild(back);
    wrap.appendChild(note);
    wrap.appendChild(el("p", "Passkey not working? Type the 6-digit code from your authenticator app (or a backup code) in the box above instead.", "muted pkhint"));
    inp.insertAdjacentElement("afterend", wrap);
    inp.addEventListener("input", function (e) { if (e.target.dataset.pk) pkShowCodeBox(e.target, false); });
  }
}
function pkApprove(inp, note, back) {
  return function (btn) {
    note.classList.remove("hidden"); note.textContent = "Waiting for your passkey…";
    btn.disabled = true;
    var options;
    api("POST", "/admin/passkeys/stepup/begin", {}).then(function (r) {
      options = r.options;
      return navigator.credentials.get(requestOptions(options));
    }).then(function (cred) {
      return api("POST", "/admin/passkeys/stepup/finish", assertionBody(options.challenge, cred));
    }).then(function (r) {
      inp.dataset.pkType = inp.type === "password" ? "text" : inp.type;
      inp.value = "pk:" + r.ticket; inp.type = "password"; inp.dataset.pk = "1";
      note.textContent = "Passkey approved. It works for one action, for two minutes.";
      back.classList.remove("hidden");
    }).catch(function (e) { note.textContent = passkeyUseErrorText(e) + (e && e.name === "NotAllowedError" ? "" : " You can also type your app code in the box above."); })
      .then(function () { btn.disabled = false; });
  };
}
try { new MutationObserver(function () { decoratePasskeyInputs(); }).observe(document.body, { childList: true, subtree: true }); } catch (e) {}
function b64uToBuf(s) {
  s = String(s).replace(/-/g, "+").replace(/_/g, "/");
  while (s.length % 4) s += "=";
  var bin = atob(s), a = new Uint8Array(bin.length);
  for (var i = 0; i < bin.length; i++) a[i] = bin.charCodeAt(i);
  return a.buffer;
}
function bufToB64u(buf) {
  var a = new Uint8Array(buf), s = "";
  for (var i = 0; i < a.length; i++) s += String.fromCharCode(a[i]);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
function passkeysSupported() { return !!(window.PublicKeyCredential && navigator.credentials && navigator.credentials.create); }
function creationOptions(o) {
  return { publicKey: {
    challenge: b64uToBuf(o.challenge), rp: o.rp,
    user: { id: b64uToBuf(o.user.id), name: o.user.name, displayName: o.user.displayName },
    pubKeyCredParams: o.pubKeyCredParams, timeout: o.timeout, attestation: o.attestation,
    authenticatorSelection: o.authenticatorSelection,
    excludeCredentials: (o.excludeCredentials || []).map(function (c) { return { type: c.type, id: b64uToBuf(c.id) }; })
  } };
}
function passkeyErrorText(e) {
  var n = e && e.name;
  if (n === "NotAllowedError") return "The passkey was cancelled or timed out. Nothing was added.";
  if (n === "InvalidStateError") return "This passkey is already added.";
  if (n === "NotSupportedError") return "Your browser or device cannot make this kind of passkey.";
  return (e && e.message) || "That did not work.";
}
function loadPasskeys() {
  var box = $("pk-box"); if (!box) return;
  api("POST", "/admin/passkeys/status", {}).then(function (d) { renderPasskeys(d || {}); })
    .catch(function () { clear(box); box.appendChild(el("p", "Passkeys could not be loaded. Reload the page to try again.", "muted")); });
}
function pkFormButtons(go, label, again) {
  var b = el("div", "", "btns");
  b.appendChild(button(label, go, "primary"));
  b.appendChild(button("Cancel", again));
  return b;
}
function renderPasskeys(d) {
  var box = $("pk-box"); if (!box) return; clear(box);
  var keys = d.passkeys || [];
  passkeysOn = keys.length > 0; decoratePasskeyInputs();
  box.appendChild(el("strong", "Passkeys (beta)"));
  if (d.unavailable) { box.appendChild(el("p", "Passkeys cannot be used on this server's address. " + d.unavailable, "muted")); return; }
  if (!passkeysSupported()) { box.appendChild(el("p", "This browser cannot make passkeys. Try a recent Chrome, Edge, Safari or Firefox.", "muted")); return; }
  box.appendChild(el("p", keys.length ? "These passkeys can be used with your password to sign in. Add a second one on another device or in another place, in case one is lost." : "None yet. A passkey can live in your password manager (for example Bitwarden), on your phone, or on a security key.", "muted"));
  var list = el("div", "", "pklist");
  keys.forEach(function (k) {
    var r = el("div", "", "row pkrow");
    var what = k.synced ? "kept in a password manager or your account (works on your other devices)" : "only on the device that made it";
    r.appendChild(el("span", k.name + " · " + what + " · " + (k.last_used_at ? "last used " + when(new Date(k.last_used_at * 1000).toISOString()) : "not used yet")));
    r.appendChild(button("Remove", function () { showPasskeyRemove(k); }, "small"));
    list.appendChild(r);
  });
  box.appendChild(list);
  var btns = el("div", "", "btns"); box.appendChild(btns);
  if (keys.length < (d.max || 10)) btns.appendChild(button("Add a passkey", showPasskeyAdd, "primary"));
  if (keys.length) btns.appendChild(button("Turn off passkeys", showPasskeysOff));
  var m = el("p", "", "msg hidden"); m.id = "pk-msg"; box.appendChild(m);
}
function showPasskeyAdd() {
  var box = $("pk-box"); clear(box);
  box.appendChild(el("strong", "Add a passkey"));
  box.appendChild(el("p", "First confirm it is you. Then your browser asks where to keep the passkey (for example Bitwarden or your phone) and you approve it.", "muted"));
  box.appendChild(field("pk-pw", "Admin password", "password"));
  box.appendChild(field("pk-code", "Code from your authenticator app (or a backup code)", "tel", "6 digits"));
  box.appendChild(field("pk-name", "A name for this passkey, so you can tell them apart", "text", "For example: Bitwarden on my laptop"));
  box.appendChild(pkFormButtons(function (btn) {
    btn.disabled = true;
    var challenge = "";
    api("POST", "/admin/passkeys/begin", { admin_password: $("pk-pw").value, code: $("pk-code").value }).then(function (r) {
      challenge = r.options.challenge;
      return navigator.credentials.create(creationOptions(r.options));
    }).then(function (cred) {
      return api("POST", "/admin/passkeys/finish", {
        challenge: challenge, id: bufToB64u(cred.rawId), name: $("pk-name").value,
        client_data_json: bufToB64u(cred.response.clientDataJSON),
        attestation_object: bufToB64u(cred.response.attestationObject)
      });
    }).then(function () { loadPasskeys(); setTimeout(function () { if ($("pk-msg")) say("pk-msg", "Passkey added. Test it by signing out and back in once you can, and keep your backup codes.", false); }, 300); })
      .catch(function (e) { say("pk-msg", passkeyErrorText(e), true); btn.disabled = false; });
  }, "Add passkey", loadPasskeys));
  var m = el("p", "", "msg hidden"); m.id = "pk-msg"; box.appendChild(m);
}
function showPasskeyRemove(k) {
  var box = $("pk-box"); clear(box);
  box.appendChild(el("strong", "Remove " + k.name + "?"));
  box.appendChild(el("p", "This passkey will no longer work for signing in. Your other passkeys and your app code are not affected.", "muted"));
  box.appendChild(field("pk-pw", "Admin password", "password"));
  box.appendChild(field("pk-code", "Code from your authenticator app (or a backup code)", "tel", "6 digits"));
  box.appendChild(pkFormButtons(function (btn) {
    btn.disabled = true;
    api("POST", "/admin/passkeys/remove", { admin_password: $("pk-pw").value, code: $("pk-code").value, id: k.id })
      .then(function () { loadPasskeys(); })
      .catch(function (e) { say("pk-msg", e.message, true); btn.disabled = false; });
  }, "Remove passkey", loadPasskeys));
  var m = el("p", "", "msg hidden"); m.id = "pk-msg"; box.appendChild(m);
}
function showPasskeysOff() {
  var box = $("pk-box"); clear(box);
  box.appendChild(el("strong", "Turn off passkeys"));
  box.appendChild(el("p", "This removes all your passkeys. Signing in will go back to your password plus the 6-digit code from your authenticator app (or a backup code). Your app code stays on.", "muted"));
  box.appendChild(field("pk-pw", "Admin password", "password"));
  box.appendChild(field("pk-code", "Code from your authenticator app (or a backup code)", "tel", "6 digits"));
  box.appendChild(pkFormButtons(function (btn) {
    btn.disabled = true;
    api("POST", "/admin/passkeys/disable", { admin_password: $("pk-pw").value, code: $("pk-code").value })
      .then(function () { renderTwofaCard(); })
      .catch(function (e) { say("pk-msg", e.message, true); btn.disabled = false; });
  }, "Turn off passkeys", loadPasskeys));
  var m = el("p", "", "msg hidden"); m.id = "pk-msg"; box.appendChild(m);
}

function startTwofaForm() {
  twofaBusy = true;
  var box = $("twofa-card"); clear(box);
  box.appendChild(el("p", "First, confirm it's you.", "muted"));
  box.appendChild(field("tf-pw", "Admin password", "password"));
  var b = el("div", "", "btns");
  b.appendChild(button("Continue", function (btn) {
    btn.disabled = true;
    api("POST", "/admin/2fa/start", { admin_password: $("tf-pw").value }).then(function (r) { showTwofaSetup(r); })
      .catch(function (e) { say("tf-msg", e.message, true); btn.disabled = false; });
  }, "primary"));
  b.appendChild(button("Cancel", function () { twofaBusy = false; renderTwofaCard(); }));
  box.appendChild(b);
  var m = el("p", "", "msg hidden"); m.id = "tf-msg"; box.appendChild(m);
}

function showTwofaSetup(r) {
  var box = $("twofa-card"); clear(box);
  box.appendChild(el("p", "1. Install an authenticator app on your phone if you don't have one (for example Google Authenticator, Microsoft Authenticator, Authy or 1Password).", "muted"));
  box.appendChild(el("p", "2. In the app, add a new account. Scan this picture, or type the key under it.", "muted"));
  var qr = el("div", "", "qrbox");
  try {
    var img = document.createElement("img"); img.alt = "QR code to add this account to your authenticator app";
    img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(window.ebpQrSvg(r.uri));
    qr.appendChild(img);
  } catch (e) {}
  box.appendChild(qr);
  var key = el("div", r.secret.replace(/(.{4})/g, "$1 ").trim(), "secret"); key.id = "tf-key"; box.appendChild(key);
  var row2 = el("div", "", "btns");
  var copy = el("button", "Copy key", "small"); copy.type = "button"; copy.setAttribute("data-copy", "tf-key"); row2.appendChild(copy);
  var open = el("a", "Open in my authenticator app"); open.href = r.uri; row2.appendChild(open);
  box.appendChild(row2);
  box.appendChild(el("p", "3. Type the 6-digit code the app now shows (it changes every 30 seconds).", "muted"));
  box.appendChild(field("tf-code", "6-digit code", "tel", "6 digits"));
  var b = el("div", "", "btns");
  b.appendChild(button("Turn on two-step sign-in", function (btn) {
    btn.disabled = true;
    api("POST", "/admin/2fa/confirm", { code: $("tf-code").value }).then(function (res) { applyTwofa(true, false); showRecovery(res.recovery_codes); renderPrompt(); })
      .catch(function (e) { say("tf-msg", e.message, true); btn.disabled = false; });
  }, "primary"));
  b.appendChild(button("Cancel", function () { twofaBusy = false; renderTwofaCard(); }));
  box.appendChild(b);
  var m = el("p", "", "msg hidden"); m.id = "tf-msg"; box.appendChild(m);
}

function showRecovery(codes) {
  var box = $("twofa-card"); clear(box);
  box.appendChild(el("strong", "Two-step sign-in is on."));
  box.appendChild(el("p", "Save these 10 backup codes somewhere safe, like your password manager. If you lose your phone, each one lets you sign in once. They are shown only now.", "muted"));
  var c = el("div", codes.join("\n"), "secret codes"); c.id = "tf-codes"; box.appendChild(c);
  var b = el("div", "", "btns");
  var copy = el("button", "Copy codes", "small"); copy.type = "button"; copy.setAttribute("data-copy", "tf-codes"); b.appendChild(copy);
  b.appendChild(button("I saved them", function () { twofaBusy = false; renderTwofaCard(); }, "primary"));
  box.appendChild(b);
}

function loadAudit() {
  api("GET", "/api/v1/audit-log?" + pageQuery("audit")).then(function (list) {
    if (pageGone("audit", list.length, loadAudit)) return;
    var a = $("audit"); clear(a);
    list.slice(0, PAGE_SIZE.audit).forEach(function (x) {
      var r = row(String(x.action).replace(/[._]/g, " "), when(x.created_at));
      // For an update, also say exactly which version (and image digest) was checked or approved,
      // so the owner can compare it afterwards with what the page showed. Only these two kinds of
      // line show their detail: it holds nothing but a version and a digest the server checked.
      if ((x.action === "admin.update_checked" || x.action === "admin.update_approved") && x.detail) {
        var w = document.createElement("div");
        w.appendChild(r);
        var d = el("div", String(x.detail), "muted");
        d.style.overflowWrap = "anywhere";
        w.appendChild(d);
        a.appendChild(w);
      } else a.appendChild(r);
    });
    if (!list.length) a.appendChild(el("span", "Nothing yet.", "muted"));
    pagerFor(a, "audit", list.length, loadAudit);
  }).catch(function (e) { $("audit").textContent = e.message; });
}

// ---- Emergency withdrawal (Settings). Folded away; nothing starts on its own.
var exState = null, exTimer = null, exAddrShown = "", exAddrBusy = false;

// A quick look at the address while typing. It cannot check the ending of an address
// (the server does that when you press Start, before anything is spent), but it
// catches the common mistakes at once: an Ark address, a test address on real money
// (or the other way round), a silent payment address, or something that is not an address.
function exCheckDest(raw) {
  var v = (raw || "").trim(), l = v.toLowerCase();
  var live = EBP_MODE === "live", test = EBP_MODE === "test";
  var example = live ? " It starts with bc1, 1 or 3." : test ? " On this play-money server it starts with tb1." : "";
  if (!v) return { ok: false, empty: true, text: "Type the regular Bitcoin (on-chain) address where the money should go." + example };
  if (/^t?ark1/.test(l)) return { ok: false, text: "That is an Ark address. An emergency withdrawal leaves Ark, so it needs a regular Bitcoin (on-chain) address." + example };
  if (/^t?sp1/.test(l)) return { ok: false, text: "Silent payment addresses cannot be used here. Use a regular Bitcoin (on-chain) address." + example };
  if (live && (/^(tb1|bcrt1)/.test(l) || /^[mn2][1-9A-HJ-NP-Za-km-z]{25,34}$/.test(v))) return { ok: false, text: "That is a test-network address, but this server uses real Bitcoin." + example };
  if (test && (/^bc1/.test(l) || /^[13][1-9A-HJ-NP-Za-km-z]{25,34}$/.test(v))) return { ok: false, text: "That is a real-Bitcoin address, but this server uses play money." + example };
  var bech = /^(bc1|tb1|bcrt1)[a-z0-9]{8,87}$/.test(l);
  var legacy = /^[13mn2][1-9A-HJ-NP-Za-km-z]{25,34}$/.test(v);
  if (!bech && !legacy) return { ok: false, text: "That does not look like a Bitcoin address. Copy it again from your wallet, all of it." + example };
  return { ok: true, text: "Looks like a regular Bitcoin address. The server checks it fully when you press Start, before anything is spent." };
}
function exChecklist() {
  var s = exState, box = $("ex-checks"); if (!s) return;
  var d = exCheckDest($("ex-dest").value);
  var needed = s.deposit_needed_sats;
  var waiting = s.onchain_pending_sats > 0 && s.fee && (s.onchain_confirmed_sats || 0) + s.onchain_pending_sats >= s.fee.broadcast_sat;
  var items = [
    { ok: needed === 0 && s.fundable !== false, text: needed === 0 && s.fundable === false ? "Fee money is on the server, but the wallet does not count it as usable yet. This page tries again every minute."
      : needed === 0 ? "Fee money is on the server and confirmed."
      : needed == null ? "The fee money needed could not be worked out just now. This page tries again every minute."
      : waiting ? "Fee money was sent and is waiting for 1 confirmation. This can take a while; nothing else is needed."
      : "Fee money: send at least " + fmtSats(needed) + " more to the address in Step 1." },
    { ok: d.ok, text: d.text },
    { ok: !!$("ex-pw").value, text: $("ex-pw").value ? "Admin password typed." : "Type your admin password." },
    { ok: !!$("ex-code").value.trim(), text: $("ex-code").value.trim() ? "Code typed." : "Type the code from your authenticator app." },
    { ok: $("ex-ok").checked, text: $("ex-ok").checked ? "You confirmed you understand." : "Tick the box above the button." }
  ];
  var left = items.filter(function (i) { return !i.ok; }).length;
  clear(box);
  var head = el("p", left ? "The button stays grey until these are done (" + left + " to go):" : "Everything is ready. Pressing the button starts the withdrawal.", left ? "muted" : "ok");
  box.appendChild(head);
  items.forEach(function (i) { box.appendChild(el("div", (i.ok ? "\u2713 " : "\u2717 ") + i.text, i.ok ? "ok" : "warn")); });
}
function exReady() {
  var s = exState;
  var d = exCheckDest($("ex-dest").value);
  var note = $("ex-dest-note");
  note.textContent = d.empty ? "A regular Bitcoin (on-chain) address, not an Ark address, from a wallet you hold outside this server. The money is sent straight there." : d.text;
  note.className = "msg " + (d.empty ? "muted" : d.ok ? "ok" : "bad");
  $("ex-start").disabled = !(s && s.allowed && s.two_step_on && s.deposit_needed_sats === 0 && s.fundable !== false && !s.in_progress_since && !(s.live || []).length &&
    $("ex-ok").checked && $("ex-pw").value && $("ex-code").value.trim() && d.ok);
  exChecklist();
}
function exFetchAddr() {
  if (exAddrBusy) return; exAddrBusy = true;
  $("ex-get-addr").classList.add("hidden");
  api("POST", "/admin/exit/deposit-address", {}).then(function (r) {
    exAddrShown = r.address;
    $("ex-addr").textContent = r.address;
    var q = $("ex-qr"); clear(q);
    try {
      var img = document.createElement("img"); img.alt = "QR code for the deposit address";
      img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(window.ebpQrSvg("bitcoin:" + r.address));
      q.appendChild(img);
    } catch (e) {}
  }).catch(function (e) {
    $("ex-addr").textContent = "Could not get the address: " + e.message;
    $("ex-get-addr").classList.remove("hidden");
  }).then(function () { exAddrBusy = false; });
}
var exPrepared = false;
var exFoldOpened = false;
// The start section stays folded until it is needed. It holds the address, password and code
// fields too, so it opens by itself while a withdrawal is running (Send needs them).
// While the emergency withdrawal is on, the row is always listed (title and one line, like the
// rest of Settings); inside it says why it cannot be started yet, if that is so.
function syncStartFold(opted, running) {
  var fold = $("ex-start-fold");
  fold.classList.toggle("hidden", !(opted || running));
  if (running && !exFoldOpened) { fold.open = true; exFoldOpened = true; }
}
// The status answer comes from the wallet and can take a few seconds. Until the first answer the
// section says so, instead of showing only the warning box.
function exLoaded() { var l = $("ex-loading"); if (l) l.classList.add("hidden"); }
function loadExit() {
  api("POST", "/admin/exit/status", {}).then(function (s) {
    exLoaded();
    exState = s;
    var f = $("ex-facts"); clear(f);
    // The emergency withdrawal is opt-in: off until the owner turns it on. One
    // that is already running always shows, whatever the switch says.
    var opted = !!s.opted_in;
    var runningNow = !!s.in_progress_since || (s.live || []).length > 0;
    var showExit = opted || runningNow;
    reserveFloor = s.reserve_floor_sats || 5000;
    $("ex-off-box").classList.toggle("hidden", showExit);
    $("ex-on-box").classList.toggle("hidden", !opted);
    $("ex-off-fold").classList.toggle("hidden", !opted);
    $("ex-facts-box").classList.toggle("hidden", !showExit);
    $("exo-floor").textContent = reserveFloor.toLocaleString("en-US");
    $("exo-twostep").classList.toggle("hidden", !!s.two_step_on);
    $("exo-state").textContent = "Turned on. The server keeps at least " + plainSats(reserveFloor) + " of regular Bitcoin for the network fees and never sends that part out" + (s.onchain_confirmed_sats == null ? "." : (s.onchain_confirmed_sats >= reserveFloor ? ". It has " + plainSats(s.onchain_confirmed_sats) + " now: enough." : ". It has " + plainSats(s.onchain_confirmed_sats) + " now: please add " + plainSats(s.reserve_short_sats == null ? reserveFloor - s.onchain_confirmed_sats : s.reserve_short_sats) + " more (see below).")) ;
    $("exo-state").className = "msg " + (s.onchain_confirmed_sats != null && s.onchain_confirmed_sats < reserveFloor ? "warn" : "ok");
    if (!showExit) {
      $("ex-refusal").className = "msg hidden";
      $("ex-deposit").classList.add("hidden");
      $("ex-start-box").classList.add("hidden");
      $("ex-running").classList.add("hidden");
      $("ex-auth").classList.add("hidden");
      $("ex-left-box").classList.toggle("hidden", !(s.onchain_confirmed_sats > 0));
      $("ex-left-note").textContent = "This takes back all of the fee money on the server (the regular Bitcoin set aside for fees), sending it to the address you typed.";
      $("ex-left").textContent = "Send leftover to my address";
      if (!$("ex-dest").value && s.destination) $("ex-dest").value = s.destination;
      if (!$("exl-dest").value && s.destination) $("exl-dest").value = s.destination;
      syncStartFold(false, false);
      exReady();
      return;
    }
    f.appendChild(row("Ark money on this server", s.ark_sats == null ? "unknown" : fmtSats(s.ark_sats)));
    f.appendChild(row("Network fees to take it out (estimate)", s.fee ? fmtSats(s.fee.total_sat) : "unknown"));
    f.appendChild(row("Fee money on the server (confirmed)", s.onchain_confirmed_sats == null ? "unknown" : fmtSats(s.onchain_confirmed_sats) + (s.onchain_pending_sats ? " (+" + fmtSats(s.onchain_pending_sats) + " waiting for a confirmation)" : "")));
    f.appendChild(row("Must start before", s.deadline ? when(s.deadline * 1000) : "unknown"));
    f.appendChild(row("Ark server answering right now", s.asp_connected === true ? "yes" : s.asp_connected === false ? "no" : "unknown"));
    var live = s.live || [];
    var running = !!s.in_progress_since || live.length > 0;
    var r = $("ex-refusal");
    if (!running && !s.two_step_on) { r.textContent = "Turn on two-step sign-in (above) first: an emergency withdrawal needs your password and a code from your authenticator app."; r.className = "msg bad"; }
    else if (!running && s.refusal) { r.textContent = s.refusal; r.className = s.unpriceable ? "msg warn" : "msg bad"; }
    else { r.className = "msg hidden"; }
    r.title = s.unpriceable ? "Coins that arrived over Lightning cannot be priced for an emergency withdrawal until a refresh turns them into standard coins. A refresh costs at most a few hundred sats and nothing leaves your server." : "";
    if (s.unpriceable && !running && !exPrepared && !s.preparing_since) {
      exPrepared = true;
      api("POST", "/admin/exit/prepare", {}).then(function () { setTimeout(loadExit, 3000); }).catch(function () {});
    }
    var canGo = !running && s.allowed && s.two_step_on;
    // Fee money can be set aside ahead of time, even when a withdrawal is not
    // allowed right now (not enough on the server, fee unknown), but not on
    // servers where the withdrawal is switched off.
    var fund = !running && !s.switched_off && !canGo;
    $("ex-deposit").classList.toggle("hidden", !(canGo || fund));
    if (fund) {
      var tgt = s.reserve_target_sats || 5000;
      var cf = s.onchain_confirmed_sats || 0, pd = s.onchain_pending_sats || 0;
      var short = Math.max(0, tgt - cf);
      $("ex-fund-title").textContent = "Keep fee money on the server";
      var frows = $("ex-fee-rows"); clear(frows);
      frows.appendChild(row("On the server now (confirmed)", fmtSats(cf)));
      if (pd > 0) frows.appendChild(row("Sent, waiting for 1 confirmation", fmtSats(pd)));
      frows.appendChild(row("Still to send", short > 0 ? fmtSats(short) : "nothing"));
      var fv = $("ex-fee-verdict");
      if (short === 0) { fv.textContent = "\u2713 Set aside: the fee money is on the server and confirmed."; fv.className = "msg ok"; }
      else if (cf + pd >= tgt) { fv.textContent = "Sent, waiting for 1 confirmation. This page checks again every minute."; fv.className = "msg warn"; }
      else { fv.textContent = "Please send " + fmtSats(short) + " to the address below, so an emergency withdrawal can be paid for."; fv.className = "msg warn"; }
      var fn = $("ex-deposit-need");
      fn.textContent = "";
      $("ex-addr-box").classList.toggle("hidden", !(short > 0));
      if (short > 0 && !exAddrShown) exFetchAddr();
    } else if (canGo) {
      $("ex-fund-title").textContent = "Step 1: put the fee money on the server";
      $("ex-deposit-need").title = "";
    }
    if (canGo && s.fee) {
      var needed = s.deposit_needed_sats, conf = s.onchain_confirmed_sats || 0, pend = s.onchain_pending_sats || 0;
      var rows = $("ex-fee-rows"); clear(rows);
      rows.appendChild(row("Fee money the server needs", fmtSats(s.fee.broadcast_sat)));
      rows.appendChild(row("On the server now (confirmed)", fmtSats(conf)));
      if (pend > 0) rows.appendChild(row("Sent, waiting for 1 confirmation", fmtSats(pend)));
      rows.appendChild(row("Still to send", needed > 0 ? fmtSats(needed) : "nothing"));
      var v = $("ex-fee-verdict");
      if (needed === 0 && s.fundable === false) { v.textContent = "Not usable yet: the wallet does not count the fee money as usable. This page checks again every minute."; v.className = "msg warn"; }
      else if (needed === 0) { v.textContent = "\u2713 Enough: the fee money is on the server and confirmed."; v.className = "msg ok"; }
      else if (conf + pend >= s.fee.broadcast_sat) { v.textContent = "\u2717 Not confirmed yet: the money was sent and is waiting for 1 confirmation. This page checks again every minute."; v.className = "msg warn"; }
      else { v.textContent = "\u2717 Not enough yet: send at least " + fmtSats(needed) + " more to the address below."; v.className = "msg warn"; }
      $("ex-deposit-need").textContent = needed > 0
        ? "The fees are paid from the server's own Bitcoin balance, which is normally empty. Send from any wallet or exchange, then wait for 1 confirmation. (The final step's fee, about " + fmtSats(s.fee.claim_sat) + ", comes out of the money itself.)"
        : "";
      $("ex-addr-box").classList.toggle("hidden", !(needed > 0));
      if (needed > 0 && !exAddrShown) exFetchAddr();
    }
    $("ex-start-box").classList.toggle("hidden", !canGo);
    $("ex-auth").classList.toggle("hidden", !(canGo || running));
    $("ex-dest").placeholder = EBP_MODE === "live" ? "bc1\u2026" : EBP_MODE === "test" ? "tb1\u2026" : "";
    if (!$("ex-dest").value && s.destination) $("ex-dest").value = s.destination;
    if (!$("exl-dest").value && s.destination) $("exl-dest").value = s.destination;
    $("ex-running").classList.toggle("hidden", !running);
    var list = $("ex-list"); clear(list);
    if (s.in_progress_since) list.appendChild(row("Started", when(s.in_progress_since * 1000)));
    live.forEach(function (e) { list.appendChild(row("Coin " + e.vtxo_id.slice(0, 10) + "…", e.words)); });
    $("ex-claim").classList.toggle("hidden", !s.claimable);
    // The fee money can be taken back. While the withdrawal is turned on, only what
    // is above the floor goes (the server works out the fee); off, all of it.
    var canBack = s.onchain_confirmed_sats > (opted ? reserveFloor : 0);
    $("ex-left-box").classList.toggle("hidden", running || !(opted || canBack));
    $("ex-left").disabled = !canBack;
    $("ex-left-note").textContent = opted
      ? "This sends back the fee money above " + plainSats(reserveFloor) + " to the address you typed (the network fee comes out of it). At least " + plainSats(reserveFloor) + " stays here while the emergency withdrawal is turned on; turn it off to take all of it back."
      : "This takes back all of the fee money on the server (the regular Bitcoin set aside for fees), sending it to the address you typed.";
    if (opted && !canBack) $("ex-left-note").textContent = "The server keeps " + plainSats(reserveFloor) + " of fee money for an emergency withdrawal, and there is nothing above that to take back right now.";
    $("ex-left").textContent = opted ? "Send back what is above " + plainSats(reserveFloor) : "Send leftover to my address";
    var why = $("ex-start-why");
    if (!running && !canGo) {
      why.textContent = (r.className.indexOf("hidden") < 0 && r.textContent) ? r.textContent : "Not available right now: it needs the fee money set aside and Ark money on the server to take out.";
      why.className = "msg warn";
    } else { why.className = "msg warn hidden"; }
    var nx = $("ex-next"), cfm = s.onchain_confirmed_sats, pnd = s.onchain_pending_sats || 0;
    if (running) { nx.textContent = "Next step: a withdrawal is running. Leave the server on and download a fresh backup (above). Open \u201CStart an emergency withdrawal\u201D below to follow it."; nx.className = "msg warn"; }
    else if (!s.two_step_on) { nx.textContent = "Next step: turn on two-step sign-in (above). An emergency withdrawal needs your password and a code."; nx.className = "msg warn"; }
    else if (cfm != null && cfm < reserveFloor && cfm + pnd >= reserveFloor) { nx.textContent = "Next step: wait. Your fee money was sent and is waiting for 1 confirmation. Nothing else to do."; nx.className = "msg warn"; }
    else if (cfm != null && cfm < reserveFloor) { nx.textContent = "Next step: send at least " + plainSats(reserveFloor - cfm) + " of fee money to the address below."; nx.className = "msg warn"; }
    else { nx.textContent = "You are set. Nothing more to do now. If you ever need it, open \u201CStart an emergency withdrawal\u201D at the bottom."; nx.className = "msg ok"; }
    syncStartFold(opted, running);
    exReady();
  }).catch(function (e) { exLoaded(); say("exo-msg", e.message, true); });
}
$("ex-box").addEventListener("toggle", function () {
  if (exTimer) { clearInterval(exTimer); exTimer = null; }
  if ($("ex-box").open) { loadExit(); exTimer = setInterval(loadExit, 60000); }
});
["ex-ok", "ex-pw", "ex-code", "ex-dest"].forEach(function (id) { $(id).addEventListener("input", exReady); $(id).addEventListener("change", exReady); });
$("ex-get-addr").addEventListener("click", exFetchAddr);
function exAction(path, extra, button, pre) {
  pre = pre || "ex";
  var body = { admin_password: $(pre + "-pw").value, code: $(pre + "-code").value.trim(), destination: $(pre + "-dest").value.trim() };
  for (var k in extra) body[k] = extra[k];
  button.disabled = true;
  return api("POST", path, body).then(function (r) {
    $(pre + "-pw").value = ""; $(pre + "-code").value = "";
    say(pre === "ex" ? "ex-msg" : "exl-msg", r.message || "Done.");
    loadExit();
  }).catch(function (e) { say(pre === "ex" ? "ex-msg" : "exl-msg", e.message, true); }).then(function () { button.disabled = false; exReady(); });
}
$("ex-start").addEventListener("click", function () { exAction("/admin/exit/start", { understood: $("ex-ok").checked }, $("ex-start")); });
$("ex-stop").addEventListener("click", function () {
  askConfirm({ title: "Stop the emergency withdrawal?", body: "Exits that can still be stopped are stopped. Any that are too far along carry on, and network fees already paid are not returned.", cancel: "Keep going", ok: "Stop" })
    .then(function (yes) { if (yes) exAction("/admin/exit/cancel", {}, $("ex-stop")); });
});
$("ex-claim").addEventListener("click", function () { exAction("/admin/exit/claim", {}, $("ex-claim")); });
$("ex-left").addEventListener("click", function () { exAction("/admin/exit/leftover", {}, $("ex-left"), "exl"); });
// Turning the emergency withdrawal on or off (it is off until the owner turns it on).
function exOptIn(on, pwId, codeId, btn) {
  btn.disabled = true;
  api("POST", "/admin/exit/optin", { on: on, admin_password: $(pwId).value, code: $(codeId).value.trim() }).then(function (r) {
    $(pwId).value = ""; $(codeId).value = "";
    say("exo-msg", r.message || "Done.");
    loadExit(); loadPayout();
  }).catch(function (e) { say("exo-msg", e.message, true); }).then(function () { btn.disabled = false; });
}
$("exo-on").addEventListener("click", function () { exOptIn(true, "exo-pw", "exo-code", $("exo-on")); });
$("exo-off-go").addEventListener("click", function () {
  askConfirm({ title: "Turn off the emergency withdrawal?", body: "Everything will be sent on to your payout address as usual, and the fee money can be taken back. You can turn it on again any time.", cancel: "Keep it on", ok: "Turn off" })
    .then(function (yes) { if (yes) exOptIn(false, "exoff-pw", "exoff-code", $("exo-off-go")); });
});

// ---- Invoices (in testing; docs/dev/INVOICES.md). Off until turned on in Settings.
// The owner makes an invoice, then copies or shares the text or a picture of it.
// Nothing here is sent anywhere by EBP; the picture is drawn in this browser.
var INV = { enabled: false, s: null, cur: null, qTimer: null, watch: null };
var INV_WARN_T = "Send this privately.";
var INV_WARN = "EBP cannot stop an email or chat message from being read or changed on the way. Someone who gets into your account or your customer's could swap in their own payment details. We recommend an encrypted email provider such as Proton Mail or an encrypted messenger such as Signal. For a large amount, confirm the amount and the last few characters of the address with your customer another way, for example by phone.";
var INV_STATUS = { pending: "Open", paid: "Paid", overpaid: "Paid (a little extra)", underpaid: "Part paid", expired: "Expired", cancelled: "Cancelled" };

function loadInvSettings() {
  return api("GET", "/api/v1/admin/invoices/settings").then(function (s) {
    INV.s = s; INV.enabled = !!s.enabled;
    if (!INV.enabled) invStopWatch();
    $("tab-inv").classList.toggle("hidden", !INV.enabled);
    renderInvSettings();
    // sats first, then each currency the server has a recent price for.
    var unit = $("inv-unit"), keepUnit = unit.value;
    clear(unit);
    var so = el("option", "sats"); so.value = "sats"; unit.appendChild(so);
    (s.currencies || []).forEach(function (c) { var o = el("option", c); o.value = c; unit.appendChild(o); });
    unit.value = Array.prototype.some.call(unit.options, function (o) { return o.value === keepUnit; }) ? keepUnit : "sats";
    if (!$("inv-num").value || $("inv-num").getAttribute("data-auto") === "1") { $("inv-num").value = s.next_number || ""; $("inv-num").setAttribute("data-auto", "1"); }
    var dl = $("inv-names"); clear(dl);
    (s.customer_names || []).forEach(function (n) { var o = el("option"); o.value = n; dl.appendChild(o); });
    return s;
  }).catch(function () {});
}
function renderInvSettings() {
  var box = $("inv-set"); clear(box);
  box.appendChild(el("p", INV.enabled
    ? "Invoices are on. The Invoices tab is at the bottom of the screen. Invoices already sent still get paid if you turn this off."
    : "Make an invoice for a customer who is not using your shop (a job, a market stall, a friend), then send it yourself by email or chat. In testing: not ready for everyday use yet.", "muted"));
  var b = el("div", "", "btns");
  b.appendChild(button(INV.enabled ? "Turn invoices off" : "Turn invoices on", function (btn) {
    btn.disabled = true;
    api("POST", "/api/v1/admin/invoices/enabled", { enabled: !INV.enabled })
      .then(function () { return loadInvSettings(); })
      .catch(function (e) { say("inv-set-msg", e.message, true); })
      .then(function () { btn.disabled = false; });
  }, INV.enabled ? "" : "primary"));
  box.appendChild(b);
  var m = el("p", "", "msg hidden"); m.id = "inv-set-msg"; box.appendChild(m);
}

// Settings, Use your own address (in testing; docs/OWN_DOMAIN.md). Every check and
// decision is made by the server; this only shows the steps and their results.
var OD = { st: null, poll: null, typed: "" };
var OD_BUSY = ["serve_requested", "main_requested", "back_requested", "retire_requested"];
function odStopPoll() { if (OD.poll) { clearInterval(OD.poll); OD.poll = null; } }
function loadAddress() {
  return api("GET", "/api/v1/admin/address").then(function (st) {
    OD.st = st; renderAddress(st);
    odStopPoll();
    if (OD_BUSY.indexOf(st.step) >= 0) OD.poll = setInterval(function () {
      if ($("v-set").classList.contains("hidden")) { odStopPoll(); return; }
      api("GET", "/api/v1/admin/address").then(function (x) {
        if (x.step !== OD.st.step) { odStopPoll(); OD.st = x; renderAddress(x); }
      }).catch(function () {});
    }, 5000);
  }).catch(function () {});
}
function odCopyRow(box, label, value, noCopy) {
  var r = el("div", "", "odrow");
  r.appendChild(el("span", label, "odk"));
  r.appendChild(el("code", value || "—", "odv"));
  if (value && !noCopy) r.appendChild(button("Copy", function (b) {
    if (navigator.clipboard) navigator.clipboard.writeText(value).then(function () { b.textContent = "Copied"; });
  }, "small"));
  box.appendChild(r);
}
function odPost(path, body, msgId, btn, then) {
  if (btn) btn.disabled = true;
  return api("POST", path, body || {}).then(function (r) {
    if (r && r.words) say(msgId, r.words, r.finding && r.finding.result !== "ready");
    return then ? then(r) : loadAddress();
  }).catch(function (e) { say(msgId, e.message, true); }).then(function () { if (btn) btn.disabled = false; });
}
function renderAddress(st) {
  var box = $("od-set"); clear(box);
  var msgId = "od-msg";
  if (!st.enabled) {
    box.appendChild(el("p", "When you are comfortable with EBP, you can move from the free sslip.io address to your own domain, like pay.myshop.com. Your current address keeps working as a backup until the new one has worked for weeks. In testing: domains are a common place for things to go wrong, so get your shop running first.", "muted"));
    var b0 = el("div", "", "btns");
    b0.appendChild(button("Turn this on", function (b) { odPost("/api/v1/admin/address/enabled", { enabled: true }, msgId, b); }, "primary"));
    box.appendChild(b0);
  } else {
    var cur = el("p", "", "muted");
    cur.textContent = "Main address: " + (st.main || "—") + (st.backups && st.backups.length ? ". Backup: " + st.backups.join(", ") + "." : ".");
    box.appendChild(cur);
    if (!st.helper_installed) box.appendChild(el("p", "This server cannot change its address from here yet: run sudo ./scripts/install-update-helper.sh once in the Console. You can still check a name.", "msg warn"));
    var step = st.step;
    if (step === "idle" || step === "checked") odStart(box, st, msgId);
    else if (OD_BUSY.indexOf(step) >= 0) box.appendChild(el("p", step === "serve_requested" ? "Setting up " + st.name + " next to your current address. Getting the padlock certificate usually takes under a minute…" : "Switching… this page updates by itself.", "msg"));
    else if (step === "serving") odServing(box, st, msgId);
    else if (step === "main") odMain(box, st, msgId);
    else if (step === "retired") box.appendChild(el("p", "Done. Your server uses only https://" + st.name + ". The free sslip.io address was given up.", "msg ok"));
  }
  var m = el("p", "", "msg hidden"); m.id = msgId; box.appendChild(m);
}
function odStart(box, st, msgId) {
  box.appendChild(el("h3", "1. Choose the name"));
  box.appendChild(el("p", "Use a name under a domain you own. Easiest: pay. in front of your shop's domain.", "muted"));
  var inp = el("input"); inp.id = "od-name"; inp.type = "text"; inp.autocomplete = "off"; inp.spellcheck = false;
  inp.placeholder = "pay.myshop.com"; inp.value = OD.typed || st.name || st.suggestion || "";
  inp.addEventListener("input", function () { OD.typed = inp.value; });
  box.appendChild(inp);
  box.appendChild(el("h3", "2. Add one record where your domain's DNS is"));
  var rec = el("div", "", "odrec");
  var label = function () { var v = (inp.value || "").trim().toLowerCase(); return v.split(".")[0] || "pay"; };
  odCopyRow(rec, "Type", "A");
  var nameRow = el("div"); rec.appendChild(nameRow);
  var drawName = function () { clear(nameRow); odCopyRow(nameRow, "Name", label()); };
  drawName(); inp.addEventListener("input", drawName);
  odCopyRow(rec, "IPv4 address", st.server_ip);
  odCopyRow(rec, "Proxy status", "DNS only", true);
  odCopyRow(rec, "TTL", "Auto", true);
  box.appendChild(rec);
  if (!st.server_ip) box.appendChild(el("p", "Use this server's public IP address (your hosting provider shows it).", "muted"));
  var cf = el("details", "", "more"); cf.appendChild(el("summary", "Where to tap in Cloudflare"));
  var ol = el("ol");
  ["Open dash.cloudflare.com and pick your domain.", "Open DNS, then Records, then Add record.", "Type: A. Name: the name above. IPv4 address: the address above.", "Turn the orange cloud OFF so it says DNS only. This matters: EBP gets its own padlock certificate.", "Save. Then come back here and press Check."].forEach(function (t) { ol.appendChild(el("li", t)); });
  cf.appendChild(ol); box.appendChild(cf);
  var other = el("details", "", "more"); other.appendChild(el("summary", "Another DNS provider"));
  other.appendChild(el("p", "Add an A record with the name and address above. If there is a proxy or CDN switch, turn it off. Delete any AAAA (IPv6) record on that name that points elsewhere.", "muted"));
  box.appendChild(other);
  box.appendChild(el("h3", "3. Check"));
  box.appendChild(el("p", "Nothing changes on your server until the check passes and you press the next button.", "muted"));
  var b = el("div", "", "btns");
  b.appendChild(button("Check", function (btn) {
    odPost("/api/v1/admin/address/check", { name: inp.value }, msgId, btn, function (r) {
      return loadAddress().then(function () { if (r && r.words) say(msgId, r.words, r.finding.result !== "ready"); });
    });
  }, st.step === "checked" ? "" : "primary"));
  if (st.step === "checked") b.appendChild(button("Serve " + st.name + " next to my current address", function (btn) {
    odPost("/api/v1/admin/address/serve", {}, msgId, btn);
  }, "primary"));
  box.appendChild(b);
}
function odServing(box, st, msgId) {
  box.appendChild(el("p", "Both addresses work now. Try it: open https://" + st.name + "/admin in a new tab.", "msg ok"));
  box.appendChild(el("h3", "4. Make it your main address"));
  box.appendChild(el("p", "New payment links and QR codes will use https://" + st.name + ". Links you already sent keep working. Passkeys you made on the old address only work there: add a passkey on the new address afterwards, or sign in with your app code.", "muted"));
  var lab = el("label", "Code from your authenticator app (if two-step sign-in is on)"); lab.setAttribute("for", "od-code");
  var code = el("input"); code.id = "od-code"; code.inputMode = "numeric"; code.autocomplete = "off"; code.placeholder = "6 digits";
  box.appendChild(lab); box.appendChild(code);
  var b = el("div", "", "btns");
  b.appendChild(button("Make " + st.name + " my main address", function (btn) {
    odPost("/api/v1/admin/address/make-main", { code: code.value.trim() || null }, msgId, btn, function (r) {
      return loadAddress().then(function () { if (r && r.words) say(msgId, r.words, true); });
    });
  }, "primary"));
  b.appendChild(button("Stop and remove " + st.name, function (btn) { odPost("/api/v1/admin/address/cancel", {}, msgId, btn); }));
  box.appendChild(b);
}
function odMain(box, st, msgId) {
  var d = st.days_left || {};
  var good = !(st.failures > 0);
  box.appendChild(el("p", good
    ? "Your own address is your main address" + (d.watch > 0 ? ". Watching it for " + d.watch + " more day" + (d.watch === 1 ? "" : "s") + "." : " and has worked well.")
    : "Your own address had a problem: " + (st.last_problem || "a check failed") + ". Your backup still works, and is kept.", good ? "msg ok" : "msg warn"));
  if (st.backups && st.backups.length) box.appendChild(el("p", good
    ? "The free backup address (" + st.backups.join(", ") + ") is given up in " + d.backup + " day" + (d.backup === 1 ? "" : "s") + " if all stays well, so a free service is not held for nothing."
    : "The backup address is not given up while there are problems.", "muted"));
  if (st.shop_moved === false) box.appendChild(el("p", "Your shop still uses the old address. In WordPress, open WooCommerce, Settings, Payments, Bitcoin, and change Server address to https://" + st.name + ". The backup is kept until it does.", "msg warn"));
  var b = el("div", "", "btns");
  if (st.backups && st.backups.length && d.backup <= 3) b.appendChild(button("Keep the backup a little longer", function (btn) { odPost("/api/v1/admin/address/keep-backup", {}, msgId, btn); }));
  if (st.backups && st.backups.length) b.appendChild(button("Go back to the backup address", function (btn) {
    askConfirm({ title: "Go back to " + st.backups[0] + "?", body: "New links will use the backup address again. Your own address keeps working, and you can make it the main address again later.", cancel: "Keep my own address", ok: "Go back", danger: false })
      .then(function (yes) { if (yes) odPost("/api/v1/admin/address/go-back", {}, msgId, btn); });
  }));
  box.appendChild(b);
}

// Money that reached an invoice but was not counted (paid after its time ran out, paid
// twice, paid after it was cancelled, a top-up too late). It is in the wallet and listed
// under Alerts; the invoice says so too, so nothing on the server is unexplained.
var RAIL_NAME = { ark: "Ark", lightning: "Lightning", onchain: "regular Bitcoin" };
function invLate(r) {
  var late = (r.payments || []).filter(function (p) { return !p.counted; });
  if (!late.length) return null;
  var rails = [];
  late.forEach(function (p) { var n = RAIL_NAME[p.rail] || p.rail; if (rails.indexOf(n) < 0) rails.push(n); });
  var label = r.status === "cancelled" ? "Paid after cancelling" : (r.status === "paid" || r.status === "overpaid") ? "Paid again" : "Paid late";
  var what = r.status === "cancelled" ? "after it was cancelled" : (r.status === "paid" || r.status === "overpaid") ? "after it was already paid" : r.status === "underpaid" ? "too late to count" : "after its 24 hours ran out";
  return { label: label, sats: r.late_sats, line: Number(r.late_sats).toLocaleString("en-US") + " sats arrived by " + rails.join(" and ") + " " + what + ". It is in your wallet." };
}
function invPills(r) {
  var w = el("span", "", "pills"), late = invLate(r);
  w.appendChild(pill(r.status, INV_STATUS[r.status]));
  if (late) w.appendChild(pill("paid", late.label));
  return w;
}
// What happened to an invoice, oldest first.
function invStory(r) {
  var ev = [{ t: r.created_at, s: "Made" }];
  if (r.status === "cancelled") ev.push({ t: null, s: "Cancelled" });
  (r.payments || []).forEach(function (p) {
    var sats = Number(p.amount_sats).toLocaleString("en-US") + " sats", by = " by " + (RAIL_NAME[p.rail] || p.rail);
    ev.push({ t: p.detected_at, s: p.counted ? "Paid " + sats + by : sats + by + " arrived after it stopped taking payments" + (p.handled ? " (marked handled under Alerts)" : " (listed under Alerts)") });
  });
  var full = (r.payments || []).some(function (p) { return p.counted; }) && (r.status === "paid" || r.status === "overpaid");
  if (r.status === "expired" || (r.status !== "cancelled" && !full && Date.parse(r.expires_at) < Date.now())) ev.push({ t: r.expires_at, s: "Time to pay ran out" });
  ev.sort(function (a, b) { return (a.t ? Date.parse(a.t) : Date.parse(r.created_at) + 1) - (b.t ? Date.parse(b.t) : Date.parse(r.created_at) + 1); });
  var list = el("ol", "", "inv-story");
  ev.forEach(function (e) { var li = el("li"); li.appendChild(el("span", e.s)); if (e.t) li.appendChild(el("span", when(e.t), "pd")); list.appendChild(li); });
  return list;
}
function invAmountLabel(r) {
  var sats = Number(r.amount_sats).toLocaleString("en-US") + " sats";
  return r.fiat_amount ? r.fiat_currency + " " + r.fiat_amount + " (" + sats + ")" : sats;
}
// The money a customer reads: the sats first, then the currency, the way the rest of EBP shows
// an amount. An invoice made in a currency says exactly that amount ("EUR 1.00"). One made in
// sats says roughly what it is in the owner's currency ("about $0.66", "about €0.61") at today's
// price: the invoice itself stays fixed in sats. Empty when no price is known.
function invFiat(r) {
  if (r.fiat_amount) return r.fiat_currency + " " + r.fiat_amount;
  var n = Number(r.amount_sats), code = FIAT ? FIAT.code : "USD", prices = (INV.s && INV.s.prices) || {};
  var rate = Number(prices[code]) > 0 ? Number(prices[code]) : (FIAT ? FIAT.rate : ((INV.s && INV.s.usd_per_btc > 0) ? Number(INV.s.usd_per_btc) : USD));
  if (!(rate > 0) || !isFinite(n) || n <= 0) return "";
  return "about " + fiatOf(n, code, rate);
}
function invCustomerAmount(r) {
  var f = invFiat(r), sats = Number(r.amount_sats).toLocaleString("en-US") + " sats";
  return f ? sats + " (" + f + ")" : sats;
}
// "Tuesday, 24 November 2026 at 6:42 PM EST (11:42 PM UTC)", in this phone's time zone.
// The UTC time is added unless this phone already uses UTC.
function invInUtc() { try { return /^(Etc\/)?(UTC|GMT|Universal|Zulu)$/.test(Intl.DateTimeFormat().resolvedOptions().timeZone || ""); } catch (e) { return false; } }
function invUtc(iso) { return new Date(iso).toLocaleString("en-US", { timeZone: "UTC", hour: "numeric", minute: "2-digit" }) + " UTC"; }
function invLocal(iso, short) {
  return new Date(iso).toLocaleString(undefined, short
    ? { day: "numeric", month: "short", hour: "numeric", minute: "2-digit", timeZoneName: "short" }
    : { weekday: "long", day: "numeric", month: "long", year: "numeric", hour: "numeric", minute: "2-digit", timeZoneName: "short" });
}
function invWhen(iso) {
  if (isNaN(new Date(iso))) return iso;
  return invLocal(iso) + (invInUtc() ? "" : " (" + invUtc(iso) + ")");
}
function invLightningLive(r) {
  return !!(r.lightning_invoice && r.lightning_expires_at && new Date(r.lightning_expires_at) > new Date());
}
// The message the owner sends. Only facts the customer needs; no customer name.
function invText(r) {
  var lines = [];
  if (r.test_mode) lines.push("TEST INVOICE: play money (signet), not real Bitcoin.", "");
  lines.push("Please pay " + invCustomerAmount(r) + " to " + r.store_name + (r.note ? " for “" + r.note + "”" : "") + " (invoice " + (r.invoice_number || "") + ").");
  if (invLightningLive(r)) {
    lines.push("", "Pay with Lightning (any Lightning wallet): paste this invoice into your wallet. It works until " + invWhen(r.lightning_expires_at) + ". After that time it will not work; ask me for a fresh one." +
      (r.lightning_fee_estimate_sat > 0 ? " It includes the Ark server's fee of " + Number(r.lightning_fee_estimate_sat).toLocaleString("en-US") + " sats." : ""));
    lines.push(r.lightning_invoice);
  }
  lines.push("", "Pay with Ark (works until " + invWhen(r.expires_at) + "): in an Ark wallet, send exactly the amount below to this address. The address does not carry the amount, so type it in yourself" +
    (r.ark_server ? ", with the wallet set to the Ark server " + r.ark_server : "") + ". Ark wallets include Noah (Android) and Arké (iPhone).");
  lines.push("AMOUNT: " + Number(r.amount_sats).toLocaleString("en-US") + " sats");
  lines.push(r.ark_address);
  return lines.join("\n");
}

// The picture: the same facts, nothing to edit later. Drawn on a canvas so it can be
// copied, shared or saved as a PNG. QR codes come from the built-in generator.
function invDrawQr(ctx, text, x, y, size) {
  var q = window.ebpQrEncode(text), n = q.size + 4, cell = size / n;
  ctx.fillStyle = "#fff"; ctx.fillRect(x, y, size, size);
  ctx.fillStyle = "#000";
  for (var r = 0; r < q.size; r++) for (var c = 0; c < q.size; c++)
    if (q.modules[r][c]) ctx.fillRect(Math.floor(x + (c + 2) * cell), Math.floor(y + (r + 2) * cell), Math.ceil(cell), Math.ceil(cell));
}
function invRound(ctx, x, y, w, h, rad) {
  ctx.beginPath(); ctx.moveTo(x + rad, y); ctx.arcTo(x + w, y, x + w, y + h, rad); ctx.arcTo(x + w, y + h, x, y + h, rad);
  ctx.arcTo(x, y + h, x, y, rad); ctx.arcTo(x, y, x + w, y, rad); ctx.closePath();
}
function invFit(ctx, text, max, weight, size) {
  var s = size; do { ctx.font = weight + " " + s + "px -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif"; s -= 2; } while (ctx.measureText(text).width > max && s > 12);
}
function invPicture(r) {
  var ln = invLightningLive(r), W = 1200, pad = 56, qr = ln ? 500 : 620, boxH = qr + 280;
  var fiatTxt = invFiat(r);
  var top = pad + (r.test_mode ? 60 : 0), headH = 250 + (fiatTxt ? 50 : 0);
  var H = top + headH + boxH + pad;
  var cv = document.createElement("canvas"); cv.width = W; cv.height = H;
  var ctx = cv.getContext("2d"), ink = "#1d1530", muted = "#5c5470";
  ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, W, H);
  ctx.strokeStyle = ink; ctx.lineWidth = 6; invRound(ctx, 3, 3, W - 6, H - 6, 40); ctx.stroke();
  ctx.textBaseline = "alphabetic"; ctx.fillStyle = ink;
  if (r.test_mode) { ctx.fillStyle = "#a31d33"; invFit(ctx, "TEST INVOICE · play money", W - 2 * pad, "700", 34); ctx.fillText("TEST INVOICE · play money", pad, pad + 34); ctx.fillStyle = ink; }
  var y = top + 44;
  invFit(ctx, r.store_name, W - 2 * pad, "700", 44); ctx.fillText(r.store_name, pad, y);
  y += 120; var amt = Number(r.amount_sats).toLocaleString("en-US") + " sats";
  invFit(ctx, amt, W - 2 * pad, "800", 104); ctx.fillText(amt, pad, y);
  if (fiatTxt) { y += 50; ctx.fillStyle = muted; invFit(ctx, fiatTxt, W - 2 * pad, "400", 38); ctx.fillText(fiatTxt, pad, y); ctx.fillStyle = ink; }
  y += 60; invFit(ctx, "Invoice " + (r.invoice_number || ""), W - 2 * pad, "400", 38); ctx.fillText("Invoice " + (r.invoice_number || ""), pad, y);
  var by = top + headH, cols = ln ? 2 : 1, gap = 40, bw = ln ? (W - 2 * pad - gap) / 2 : W - 2 * pad;
  function box(i, text, title, sub, sub2, big) {
    var bx = pad + i * (bw + gap);
    ctx.strokeStyle = ink; ctx.lineWidth = 4; invRound(ctx, bx, by, bw, boxH, 28); ctx.stroke();
    invDrawQr(ctx, text, bx + (bw - qr) / 2, by + 24, qr);
    ctx.fillStyle = ink; ctx.textAlign = "center";
    invFit(ctx, title, bw - 40, "700", 44); ctx.fillText(title, bx + bw / 2, by + qr + 86);
    if (big) {
      // Ark: the code holds no amount, so the amount is the biggest thing in the box.
      invFit(ctx, big, bw - 40, "800", 64); ctx.fillText(big, bx + bw / 2, by + qr + 160);
      ctx.fillStyle = muted; invFit(ctx, sub, bw - 40, "400", 30); ctx.fillText(sub, bx + bw / 2, by + qr + 206);
      if (sub2) { invFit(ctx, sub2, bw - 40, "400", 30); ctx.fillText(sub2, bx + bw / 2, by + qr + 246); }
    } else {
      ctx.fillStyle = muted; invFit(ctx, sub, bw - 40, "400", 32); ctx.fillText(sub, bx + bw / 2, by + qr + 136);
      if (sub2) { invFit(ctx, sub2, bw - 40, "400", 32); ctx.fillText(sub2, bx + bw / 2, by + qr + 180); }
    }
    ctx.textAlign = "left";
  }
  if (ln) box(0, "lightning:" + r.lightning_invoice, "Lightning", "Works until " + invLocal(r.lightning_expires_at, true), invInUtc() ? "" : "(" + invUtc(r.lightning_expires_at) + ")");
  box(cols - 1, r.ark_address, "Ark", "Type this amount in your wallet", "Works until " + invLocal(r.expires_at, true) + (r.ark_server ? " \u00b7 " + r.ark_server : ""), amt);
  return cv;
}
function invCopyText(text, msgId, okText) {
  var done = function () { say(msgId, okText || "Copied. Paste it into an encrypted email or Signal message."); };
  if (navigator.clipboard && navigator.clipboard.writeText) {
    return navigator.clipboard.writeText(text).then(done, function () { say(msgId, "Your browser would not copy. Select the text above and copy it.", true); });
  }
  say(msgId, "Your browser cannot copy here. Select the text above and copy it.", true);
}
function invCopyPicture(cv, msgId) {
  try {
    if (!navigator.clipboard || !navigator.clipboard.write || typeof ClipboardItem === "undefined") throw new Error("no");
    var blob = new Promise(function (ok) { cv.toBlob(ok, "image/png"); });
    navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]).then(function () {
      say(msgId, "Picture copied. Paste it into an encrypted email or Signal message.");
    }, function () { say(msgId, "Your browser would not copy the picture. Use Save picture or Share instead.", true); });
  } catch (e) { say(msgId, "Your browser cannot copy pictures. Use Save picture or Share instead.", true); }
}
function invSavePicture(cv, name, msgId) {
  cv.toBlob(function (blob) {
    if (!blob) { say(msgId, "Could not make the picture.", true); return; }
    var a = document.createElement("a"), url = URL.createObjectURL(blob);
    a.href = url; a.download = name; document.body.appendChild(a); a.click(); document.body.removeChild(a);
    setTimeout(function () { URL.revokeObjectURL(url); }, 10000);
    say(msgId, "The picture is saving.");
  }, "image/png");
}
function invShare(text, cv, name, msgId) {
  cv.toBlob(function (blob) {
    var data = { text: text };
    try { var f = new File([blob], name, { type: "image/png" }); if (navigator.canShare && navigator.canShare({ files: [f] })) data = { text: text, files: [f] }; } catch (e) {}
    navigator.share(data).catch(function (e) { if (e && e.name !== "AbortError") say(msgId, "Could not open sharing. Use Copy instead.", true); });
  }, "image/png");
}

// While an open invoice is on screen, ask the server for it every 15 seconds, so the
// owner can leave it up and watch it turn Paid. Stops when it closes or the tab changes.
var INV_POLL_MS = 15000;
function invStopWatch() { if (INV.watch) { clearInterval(INV.watch); INV.watch = null; } INV.waitTok = null; }
function invSig(r) {
  return JSON.stringify([r.status, r.paid_sats, r.lightning_invoice, r.can_refresh_lightning,
    (r.payments || []).map(function (p) { return [p.amount_sats, p.counted, p.handled]; })]);
}
function invOpen(r) { return r.status === "pending" || r.status === "underpaid"; }
function invLeft(r) {
  var ms = Date.parse(r.expires_at) - Date.now();
  if (!(ms > 0)) return "Time to pay has run out.";
  var mins = Math.ceil(ms / 60000), h = Math.floor(mins / 60), m = mins % 60;
  return (h ? h + " h" : "") + (h && m ? " " : "") + (m || !h ? m + " min" : "") + " left to pay.";
}
function invFetch(id) { return api("GET", "/api/v1/admin/invoices/" + encodeURIComponent(id)); }
function invWatch(r) {
  invStopWatch();
  if (!invOpen(r)) return;
  var sig = invSig(r), tok = {};
  INV.waitTok = tok;
  // The "time left" line ticks on its own; it asks the server for nothing.
  INV.watch = setInterval(function () {
    if (!INV.cur || INV.cur.id !== r.id || $("v-inv").classList.contains("hidden")) { invStopWatch(); return; }
    var left = $("inv-left"); if (left) left.textContent = invLeft(r);
  }, INV_POLL_MS);
  // The server holds this request until the invoice changes (like the checkout page's), or for 15
  // seconds, so a payment shows up at once. Answered at once by an older server: then wait a few
  // seconds before asking again, as the old timer did.
  var ask = function () {
    if (INV.waitTok !== tok) return;
    if (!INV.cur || INV.cur.id !== r.id || $("v-inv").classList.contains("hidden")) { invStopWatch(); return; }
    if (document.hidden) { setTimeout(ask, 3000); return; }
    var t0 = Date.now();
    api("GET", "/api/v1/admin/invoices/" + encodeURIComponent(r.id) + "?wait=15&seen=" + encodeURIComponent(r.status) + "&got=" + (Number(r.paid_sats) || 0)).then(function (x) {
      if (INV.waitTok !== tok) return;
      if (invSig(x) !== sig) {
        var nowPaid = x.status === "paid" || x.status === "overpaid";
        renderInvoice(x); loadInvList();
        if (nowPaid) say("inv-out-msg", "Paid. The money is in your wallet.");
        return;
      }
      setTimeout(ask, Date.now() - t0 < 1000 ? INV_POLL_MS / 5 : 0);
    }).catch(function () { setTimeout(ask, INV_POLL_MS / 3); });
  };
  ask();
}

// Fill the "new invoice" form from an earlier invoice (Invoice again, or the rest of a
// part payment). Nothing is made until the owner checks it and presses Make the invoice.
function invFill(o) {
  var unit = $("inv-unit"), hasCur = o.currency && Array.prototype.some.call(unit.options, function (x) { return x.value === o.currency; });
  if (hasCur) { unit.value = o.currency; $("inv-amt").value = o.fiat; }
  else { unit.value = "sats"; $("inv-amt").value = String(o.sats); }
  $("inv-note").value = (o.note || "").slice(0, 200);
  $("inv-cust").value = o.customer || "";
  if (o.customer) $("inv-more").open = true;
  $("inv-num").setAttribute("data-auto", "1"); $("inv-num").value = (INV.s && INV.s.next_number) || "";
  invHint();
  say("inv-msg", o.msg + (hasCur ? " The sats amount is worked out again at today's price." : ""));
  try { $("inv-new").scrollIntoView({ behavior: "smooth" }); $("inv-amt").focus({ preventScroll: true }); } catch (e) {}
}
function invSats(n) { return Number(n).toLocaleString("en-US") + " sats"; }
// The receipt the owner can send once an invoice is paid. Facts only; no customer name.
function invReceipt(r) {
  var lines = [];
  if (r.test_mode) lines.push("TEST RECEIPT: play money (signet), not real Bitcoin.", "");
  lines.push("Receipt from " + r.store_name);
  lines.push("Invoice " + (r.invoice_number || "") + (r.note ? ": " + r.note : ""));
  lines.push(r.status === "overpaid"
    ? "Paid: " + invSats(r.paid_sats) + " (the invoice was for " + invAmountLabel(r) + ")"
    : "Paid in full: " + invAmountLabel(r));
  if (r.paid_at) lines.push("Paid on " + invWhen(r.paid_at));
  lines.push("", "Thank you!");
  return lines.join("\n");
}

// Branded PNG receipt card for a paid/overpaid invoice (no customer name).
function invReceiptPicture(r) {
  var W = 640, H = r.test_mode ? 390 : 340, pad = 28;
  var cv = document.createElement("canvas"); cv.width = W; cv.height = H;
  var ctx = cv.getContext("2d");
  ctx.fillStyle = "#fff8ec"; ctx.fillRect(0, 0, W, H);
  ctx.strokeStyle = "#1d1530"; ctx.lineWidth = 4; ctx.strokeRect(10, 10, W - 20, H - 20);
  var y = pad + 12;
  if (r.test_mode) {
    ctx.fillStyle = "#fff1b8"; ctx.fillRect(pad, y - 6, W - pad * 2, 34);
    ctx.strokeStyle = "#1d1530"; ctx.lineWidth = 2; ctx.strokeRect(pad, y - 6, W - pad * 2, 34);
    ctx.fillStyle = "#1d1530"; ctx.font = "bold 14px sans-serif";
    ctx.fillText("TEST RECEIPT: play money (signet), not real Bitcoin.", pad + 10, y + 16);
    y += 48;
  }
  var acc = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim() || "#ff8a00";
  ctx.fillStyle = acc; ctx.beginPath(); ctx.arc(pad + 10, y + 8, 10, 0, Math.PI * 2); ctx.fill();
  ctx.strokeStyle = "#1d1530"; ctx.lineWidth = 2; ctx.stroke();
  ctx.fillStyle = "#1d1530"; ctx.font = "bold 24px sans-serif";
  ctx.fillText(String(r.store_name || "Receipt").slice(0, 36), pad + 30, y + 16);
  // Green Paid pill
  ctx.fillStyle = "#d8f5ec"; ctx.fillRect(W - pad - 118, y - 8, 118, 32);
  ctx.strokeStyle = "#0b6556"; ctx.lineWidth = 2; ctx.strokeRect(W - pad - 118, y - 8, 118, 32);
  ctx.fillStyle = "#0b6556"; ctx.font = "bold 15px sans-serif";
  ctx.fillText("\u2713 Paid", W - pad - 92, y + 13);
  y += 48;
  ctx.fillStyle = "#5c5470"; ctx.font = "600 16px sans-serif";
  ctx.fillText("Receipt for Invoice " + (r.invoice_number || ""), pad, y);
  y += 42;
  ctx.fillStyle = "#1d1530"; ctx.font = "bold 32px sans-serif";
  ctx.fillText(invAmountLabel(r), pad, y);
  y += 32;
  if (r.status === "overpaid") {
    ctx.fillStyle = "#5c5470"; ctx.font = "15px sans-serif";
    ctx.fillText("Received: " + invSats(r.paid_sats), pad, y);
    y += 24;
  }
  if (r.note) {
    ctx.fillStyle = "#1d1530"; ctx.font = "16px sans-serif";
    ctx.fillText("For: " + String(r.note).slice(0, 60), pad, y);
    y += 26;
  }
  if (r.paid_at) {
    ctx.fillStyle = "#5c5470"; ctx.font = "15px sans-serif";
    ctx.fillText("Paid on " + invWhen(r.paid_at), pad, y);
    y += 28;
  }
  ctx.fillStyle = "#0b6556"; ctx.font = "bold 16px sans-serif";
  ctx.fillText("Paid in full. Thank you!", pad, H - pad - 4);
  return cv;
}
function renderInvoice(r) {
  INV.cur = r;
  invWatch(r);
  var box = $("inv-out"); clear(box); box.classList.remove("hidden");
  var open = r.status === "pending" || r.status === "underpaid";
  box.appendChild(el("h2", "Invoice " + (r.invoice_number || "")));
  var top = el("div", "", "row"); top.appendChild(el("span", invAmountLabel(r), "pa")); top.appendChild(invPills(r)); box.appendChild(top);
  if (r.customer_name) box.appendChild(row("Customer", r.customer_name));
  if (r.paid_at) box.appendChild(row("Paid", when(r.paid_at)));
  else box.appendChild(row(open ? "Open until" : "Was open until", when(r.expires_at)));
  if (open) { var left = el("p", invLeft(r), "muted"); left.id = "inv-left"; box.appendChild(left); }
  if (r.status === "underpaid") box.appendChild(el("p", "Part paid: " + Number(r.paid_sats).toLocaleString("en-US") + " of " + Number(r.amount_sats).toLocaleString("en-US") + " sats so far.", "muted"));
  var late = invLate(r);
  if (late) {
    var open_ = (r.payments || []).filter(function (p) { return !p.counted && !p.handled; });
    var todo = open_.filter(function (p) { return p.unmatched_id; });
    var lb = el("p", late.line + (open_.length
      ? " It is also listed under Alerts. Once you have dealt with it (kept it, refunded it, or counted it yourself), mark it handled."
      : " You marked it handled."), open_.length ? "msg warn" : "msg");
    lb.id = "inv-late"; box.appendChild(lb);
    if (todo.length) {
      var hb = el("div", "", "btns");
      hb.appendChild(button("Mark handled", function (btn) {
        btn.disabled = true;
        Promise.all(todo.map(function (p) { return api("POST", "/api/v1/unmatched-payments/" + encodeURIComponent(p.unmatched_id) + "/resolve", {}); }))
          .then(function () { return invFetch(r.id); })
          .then(function (x) { renderInvoice(x); loadInvList(); say("inv-out-msg", "Marked handled. It stays in What happened below and under Alerts."); })
          .catch(function (e) { btn.disabled = false; say("inv-out-msg", e.message, true); });
      }));
      box.appendChild(hb);
    }
  }
  box.appendChild(el("h3", "What happened"));
  var story = invStory(r); story.id = "inv-story"; box.appendChild(story);
  var msgId = "inv-out-msg";
  if (open) {
    var text = invText(r), name = "invoice-" + String(r.invoice_number || "").replace(/[^A-Za-z0-9_-]+/g, "-") + ".png";
    var arkAmt = el("div", "", "ark-amt"); arkAmt.id = "inv-ark-amt";
    arkAmt.appendChild(el("span", "Ark payers type this amount in themselves (the Ark code holds no amount):"));
    arkAmt.appendChild(el("strong", Number(r.amount_sats).toLocaleString("en-US") + " sats"));
    box.appendChild(arkAmt);
    box.appendChild(el("p", "Send your customer the text or the picture (or both):", "muted"));
    var t = el("div", text, "inv-text"); t.id = "inv-text"; box.appendChild(t);
    var b1 = el("div", "", "btns");
    b1.appendChild(button("Copy text", function () { invCopyText(text, msgId); }, "primary"));
    var cv = invPicture(r);
    if (navigator.share) b1.appendChild(button("Share", function () { invShare(text, cv, name, msgId); }));
    box.appendChild(b1);
    var img = el("img", undefined, "inv-pic"); img.alt = "Picture of invoice " + (r.invoice_number || "") + " with its QR codes"; img.id = "inv-pic";
    try { img.src = cv.toDataURL("image/png"); } catch (e) {}
    box.appendChild(img);
    var b2 = el("div", "", "btns");
    b2.appendChild(button("Copy picture", function () { invCopyPicture(cv, msgId); }));
    b2.appendChild(button("Save picture", function () { invSavePicture(cv, name, msgId); }));
    box.appendChild(b2);
    var w = el("div", "", "warnbox"); w.id = "inv-warn"; w.setAttribute("role", "note");
    w.appendChild(el("strong", INV_WARN_T)); w.appendChild(document.createTextNode(INV_WARN)); box.appendChild(w);
    if (!invLightningLive(r)) box.appendChild(el("p", r.lightning_invoice ? "The Lightning invoice has run out. The Ark address still works." : "No Lightning invoice right now. The Ark address works.", "muted"));
    var b3 = el("div", "", "btns");
    if (r.can_refresh_lightning) b3.appendChild(button("Make a fresh Lightning invoice", function (btn) {
      btn.disabled = true;
      api("POST", "/api/v1/admin/invoices/" + encodeURIComponent(r.id) + "/lightning", {}).then(function (x) { renderInvoice(x); loadInvList(); })
        .catch(function (e) { btn.disabled = false; say(msgId, e.message, true); });
    }));
    if (r.status === "pending") b3.appendChild(button("Cancel this invoice", function (btn) {
      askConfirm({ title: "Cancel invoice " + (r.invoice_number || "") + "?", body: "Your customer can no longer pay it. If they pay anyway, the money still arrives and shows under Alerts.", cancel: "Keep it", ok: "Cancel the invoice" })
        .then(function (yes) {
          if (!yes) return;
          btn.disabled = true;
          api("POST", "/api/v1/admin/invoices/" + encodeURIComponent(r.id) + "/cancel", {}).then(function (x) { renderInvoice(x); loadInvList(); })
            .catch(function (e) { btn.disabled = false; say(msgId, e.message, true); });
        });
    }));
    if (b3.firstChild) box.appendChild(b3);
  }
  if (r.status === "paid" || r.status === "overpaid") {
    var rtext = r.receipt_text || invReceipt(r);
    var rname = "receipt-" + String(r.invoice_number || "").replace(/[^A-Za-z0-9_-]+/g, "-") + ".png";
    box.appendChild(el("h3", "Receipt"));
    box.appendChild(el("p", "Send your customer a receipt (text or picture):", "muted"));
    var rt = el("div", rtext, "inv-text"); rt.id = "inv-receipt"; box.appendChild(rt);
    var rcv = invReceiptPicture(r);
    var rimg = el("img", undefined, "inv-pic"); rimg.alt = "Receipt picture for invoice " + (r.invoice_number || ""); rimg.id = "inv-receipt-pic";
    try { rimg.src = rcv.toDataURL("image/png"); } catch (e) {}
    box.appendChild(rimg);
    var rb = el("div", "", "btns");
    rb.appendChild(button("Copy receipt", function () { invCopyText(rtext, msgId, "Receipt copied."); }, "primary"));
    rb.appendChild(button("Copy receipt picture", function () { invCopyPicture(rcv, msgId); }));
    rb.appendChild(button("Save receipt picture", function () { invSavePicture(rcv, rname, msgId); }));
    if (navigator.share) rb.appendChild(button("Share receipt", function () { invShare(rtext, rcv, rname, msgId); }));
    box.appendChild(rb);
  }
  var b4 = el("div", "", "btns");
  var rest = r.amount_sats - r.paid_sats;
  // Not when late money has arrived: it may be the rest, sent too late, so billing
  // again could charge the customer twice. The late line above says what came.
  if (r.status === "expired" && r.paid_sats > 0 && rest > 0 && !(r.late_sats > 0)) {
    b4.appendChild(button("Make a new invoice for the " + invSats(rest) + " still owed", function () {
      invFill({ sats: rest, customer: r.customer_name, note: "Rest of invoice " + (r.invoice_number || "") + (r.note ? ": " + r.note : ""),
        msg: "Filled in from invoice " + (r.invoice_number || "") + ": the " + invSats(rest) + " still owed. Check it, then press Make the invoice." });
    }, "primary"));
  }
  b4.appendChild(button("Invoice again", function () {
    invFill({ sats: r.amount_sats, currency: r.fiat_currency, fiat: r.fiat_amount, customer: r.customer_name, note: r.note,
      msg: "Filled in from invoice " + (r.invoice_number || "") + ". Change anything you need, then press Make the invoice." });
  }));
  var plink = el("a", "Print / Save PDF", "btn"); plink.id = "inv-print";
  plink.href = "/api/v1/admin/invoices/" + encodeURIComponent(r.id) + "/print";
  plink.target = "_blank"; plink.rel = "noopener noreferrer";
  b4.appendChild(plink);
  box.appendChild(b4);
  var m = el("p", "", "msg hidden"); m.id = msgId; box.appendChild(m);
}

function loadInvList() {
  var q = $("inv-q").value.trim();
  api("GET", "/api/v1/admin/invoices?limit=100" + (q ? "&q=" + encodeURIComponent(q) : "")).then(function (list) {
    var box = $("inv-list"); clear(box);
    list.forEach(function (r) {
      var wrap = el("div", "", "inv-item");
      var b = el("button", "", "inv-row"); b.type = "button";
      var l = el("span", "", "pl");
      l.appendChild(el("span", invAmountLabel(r), "pa"));
      l.appendChild(el("span", "Invoice " + (r.invoice_number || "") + (r.customer_name ? " · " + r.customer_name : ""), "pd"));
      var late = invLate(r);
      if (late) l.appendChild(el("span", late.line, "pd late"));
      else if (r.status === "underpaid") l.appendChild(el("span", "Part paid: " + Number(r.paid_sats).toLocaleString("en-US") + " of " + Number(r.amount_sats).toLocaleString("en-US") + " sats", "pd"));
      b.appendChild(l); b.appendChild(invPills(r));
      b.addEventListener("click", function () { renderInvoice(r); try { $("inv-out").scrollIntoView({ behavior: "smooth" }); } catch (e) {} });
      var dup = el("button", "Duplicate", "small"); dup.type = "button";
      dup.addEventListener("click", function () {
        invFill({ sats: r.amount_sats, currency: r.fiat_currency, fiat: r.fiat_amount, customer: r.customer_name, note: r.note,
          msg: "Duplicated from invoice " + (r.invoice_number || "") + ". Check it, then press Make the invoice." });
      });
      wrap.appendChild(b); wrap.appendChild(dup);
      box.appendChild(wrap);
    });
    if (!list.length) box.appendChild(el("span", q ? "No invoice matches that search." : "No invoices yet. Make your first one above.", "muted"));
  }).catch(function (e) { $("inv-list").textContent = e.message; });
}

function invHint() {
  var v = $("inv-amt").value.trim(), h = $("inv-amt-hint");
  if ($("inv-unit").value === "sats" && /^\d+$/.test(v) && FIAT) h.textContent = "About " + fmtSats(Number(v)).replace(/^.*\(|\)$/g, "") + ".";
  else if ($("inv-unit").value !== "sats") h.textContent = "Turned into sats at today's price when you make the invoice. The sats amount then stays fixed.";
  else h.textContent = "";
}
$("inv-amt").addEventListener("input", invHint);
$("inv-unit").addEventListener("change", invHint);
$("inv-num").addEventListener("input", function () { $("inv-num").setAttribute("data-auto", "0"); });
$("inv-q").addEventListener("input", function () { clearTimeout(INV.qTimer); INV.qTimer = setTimeout(loadInvList, 300); });
$("icsv-go").addEventListener("click", function () { downloadCsv("icsv-go", "icsv-msg", "/api/v1/admin/invoices.csv", "ebp-invoices-"); });
$("inv-go").addEventListener("click", function () {
  var v = $("inv-amt").value.trim().replace(/,/g, ""), body = {
    note: $("inv-note").value, invoice_number: $("inv-num").value,
    customer_name: $("inv-cust").value
  };
  if ($("inv-unit").value === "sats") {
    if (!/^\d+$/.test(v) || Number(v) <= 0) { say("inv-msg", "Enter the amount in whole sats, like 25000.", true); return; }
    body.sats = Number(v);
  } else {
    if (!/^\d+(\.\d{1,2})?$/.test(v) || Number(v) <= 0) { say("inv-msg", "Enter the amount as a number, like 25 or 25.50.", true); return; }
    body.fiat = { currency: $("inv-unit").value, amount: v };
  }
  var big = invBigAmount(body);
  if (!big) { invCreate(body); return; }
  askConfirm({ title: "Make an invoice for " + big.label + "?", body: big.why + " Check the amount before you send it.", cancel: "Go back and check", ok: "Yes, make it", danger: false })
    .then(function (yes) { if (yes) invCreate(body); else try { $("inv-amt").focus(); } catch (e) {} });
});
// "Is this right?" before an invoice far bigger than usual: a typo like 250000 for
// 25000 is the easiest way to confuse or overcharge a customer.
var INV_BIG_USD = 500, INV_BIG_TIMES = 10;
function invBigAmount(body) {
  var s = INV.s || {}, prices = s.prices || {}, usdPer = s.usd_per_btc > 0 ? Number(s.usd_per_btc) : (USD > 0 ? USD : null);
  var sats = body.sats, label;
  if (body.fiat) {
    var p = Number(prices[body.fiat.currency]);
    sats = p > 0 ? Math.round(Number(body.fiat.amount) / p * 1e8) : null;
    label = body.fiat.currency + " " + body.fiat.amount + (sats ? " (about " + invSats(sats) + ")" : "");
  } else label = invSats(sats);
  var usd = body.fiat && body.fiat.currency === "USD" ? Number(body.fiat.amount) : (sats && usdPer ? sats / 1e8 * usdPer : null);
  var largest = Number(s.largest_sats) || 0, why = [];
  if (usd != null && usd >= INV_BIG_USD) why.push("That is about $" + Math.round(usd).toLocaleString("en-US") + ".");
  else if (usd == null && sats >= 1000000) why.push("That is a large amount.");
  if (largest > 0 && sats > INV_BIG_TIMES * largest && (usd != null ? usd >= 50 : sats >= 50000))
    why.push("It is more than " + INV_BIG_TIMES + " times your largest invoice so far (" + invSats(largest) + ").");
  return why.length ? { label: label, why: why.join(" ") } : null;
}
function invCreate(body) {
  var b = $("inv-go"); b.disabled = true; $("inv-msg").className = "msg hidden";
  api("POST", "/api/v1/admin/invoices", body).then(function (r) {
    $("inv-amt").value = ""; $("inv-note").value = ""; $("inv-cust").value = ""; $("inv-num").setAttribute("data-auto", "1"); $("inv-num").value = "";
    invHint(); renderInvoice(r); loadInvList(); loadInvSettings();
    try { $("inv-out").scrollIntoView({ behavior: "smooth" }); } catch (e) {}
  }).catch(function (e) { say("inv-msg", e.message, true); }).then(function () { b.disabled = false; });
}

boot();
})();
