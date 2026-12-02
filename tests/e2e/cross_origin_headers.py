#!/usr/bin/env python3
"""The cross-origin headers (Cross-Origin-Opener-Policy and Cross-Origin-Resource-Policy,
both "same-origin"), tested in a real browser with two real websites.

Why this test exists: these headers can only do harm by breaking something that works.
So it checks that
  * the customer's journey is untouched: the shop sends them here (by a real HTTP redirect,
    and by a script, which is what an AJAX checkout does), the checkout shows its QR
    picture and, once paid, its mascot; "back to the shop" works and so does the browser's
    Back button; no console message complains about either header;
  * the pages' own work is untouched: calls to the server, downloads from a blob address,
    pictures drawn on a canvas;
  * the protection is real: another website cannot embed our picture, script or style
    sheet, cannot read our answers, and a popup it opens from us loses its link back;
  * nothing in our own code opens a popup or a new tab without "noopener" (that is the one
    thing the opener policy would change).
Two small local web servers stand in for the shop and for EBP (the server's answers are
mocked; the two headers are read from src/routes/mod.rs, see page_assets.py, so a change
there is tested here). Real servers, not browser-side mocks, because the browser only
enforces the resource policy on answers that really came over the network.
Run: python3 tests/e2e/cross_origin_headers.py
"""
import json, os, re, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from playwright.sync_api import sync_playwright
from page_assets import HEADERS, watch_csp, ROOT

HTML = open(os.path.join(ROOT, "assets", "checkout.html"), "rb").read()
QR = open(os.path.join(ROOT, "assets", "qr.js"), "rb").read()
INV = "inv_cors1"
BAD_WORDS = ("cross-origin-opener-policy", "cross-origin-resource-policy", "cross origin opener", "cross origin resource")
TYPES = {".js": "application/javascript", ".css": "text/css", ".png": "image/png"}


def invoice(ret):
    return {"return_url": ret + "/order/7", "store_name": "Test Shop", "status": "pending",
            "amount_sats": 1500, "fiat_currency": "USD", "fiat_amount": "1.00",
            "ark_address": "tark1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq",
            "expires_at_unix": int(time.time()) + 600, "lightning": None, "test_mode": True}


def loopback_names():
    """Three different hostnames for this machine, so each is its own origin: 127.0.0.1, .2 and .3
    (all loopback, all count as secure, no name lookup). Systems that only know 127.0.0.1 use localhost."""
    import socket
    names = ["127.0.0.1", "127.0.0.2", "127.0.0.3"]
    try:
        for n in names[1:]:
            t = socket.socket(); t.bind((n, 0)); t.close()
        return names
    except OSError:
        return ["127.0.0.1", "localhost", "[::1]"]


class Site:
    """A tiny local website. `answer(path, site)` returns (status, content type, body bytes, extra headers)."""

    def __init__(self, host, answer, port=0):
        site = self
        self.hits, self.answer = [], answer

        class H(BaseHTTPRequestHandler):
            def do_GET(self):
                path = self.path.split("?")[0]
                site.hits.append(path)
                code, ctype, body, extra = site.answer(path, site)
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                for k, v in extra.items():
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *a):
                pass

        # all addresses, so the same server can also be reached under a second name (the "own address" case)
        self.server = ThreadingHTTPServer(("0.0.0.0", port), H)
        self.port = self.server.server_address[1]
        self.origin = f"http://{host}:{self.port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def stop(self):
        self.server.shutdown()


def ebp_answer(path, site, headers=None):
    """The mocked EBP: every answer carries the server's headers (the real ones, read from mod.rs)."""
    h = dict(HEADERS) if headers is None else headers
    if path.startswith("/assets/mascot/"):
        fn = os.path.join(ROOT, "assets", "mascot", os.path.basename(path))
        return 200, "image/png", open(fn, "rb").read(), h
    if path == "/assets/qr.js":
        return 200, TYPES[".js"], QR, h
    if path.startswith("/assets/") and path.count("/") == 2:
        fn = os.path.join(ROOT, "assets", path[len("/assets/"):])
        ext = os.path.splitext(fn)[1]
        if ext in (".js", ".css") and os.path.isfile(fn):
            return 200, TYPES[ext], open(fn, "rb").read(), h
    if path.endswith("/json"):
        return 200, "application/json", json.dumps(invoice(site.shop_origin)).encode(), h
    if path.endswith("/status"):
        site.status_calls += 1
        st = "pending" if site.status_calls <= site.paid_after else "paid"
        return 200, "application/json", json.dumps({"status": st}).encode(), h
    if path == "/blob-demo":
        return 200, "text/html", b"<!doctype html><title>x</title><p>x</p>", h
    return 200, "text/html", HTML, h


def shop_answer(path, site):
    """A typical shop: no hardening headers at all."""
    if path == "/redirect":   # the shop answers a checkout with an HTTP redirect to EBP
        return 302, "text/plain", b"", {"Location": f"{site.ebp_origin}/i/{INV}"}
    if path == "/script":     # or its page runs a script that goes there (an AJAX checkout)
        body = f"<!doctype html><title>shop</title><script>location.href = '{site.ebp_origin}/i/{INV}';</script>"
        return 200, "text/html", body.encode(), {}
    return 200, "text/html", b"<!doctype html><title>shop</title><h1>The shop</h1>", {}


class World:
    def __init__(self, pw, paid_after=1):
        names = loopback_names()
        self.alias_host = names[2]                      # a second name for EBP (own address next to the backup address)
        self.ebp = Site(names[0], ebp_answer)           # different hostnames are different origins, and loopback
        self.shop = Site(names[1], shop_answer)         # counts as secure, so the opener policy applies
        self.ebp.shop_origin, self.shop.ebp_origin = self.shop.origin, self.ebp.origin
        self.ebp_alias = f"http://{self.alias_host}:{self.ebp.port}"
        self.ebp.status_calls, self.ebp.paid_after = 0, paid_after
        self.b = pw.chromium.launch()
        self.ctx = self.b.new_context(viewport={"width": 390, "height": 800})
        self.console, self.errors = [], []
        self.ctx.on("console", lambda m: self.console.append(m.text))

    def page(self):
        p = self.ctx.new_page()
        p.on("pageerror", lambda e: self.errors.append(str(e)))
        watch_csp(p, self.errors)
        return p

    def close(self):
        self.b.close(); self.ebp.stop(); self.shop.stop()


def complaints(world):
    return [m for m in world.console if any(w in m.lower() for w in BAD_WORDS)]


results = []


def until(page, js, secs=8.0):
    """Poll a yes/no expression in the page until it is true or the time is up. (Playwright's own
    "wait for this script to be true" evaluates a string, which the page's strict policy blocks;
    evaluate() is fine.)"""
    end = time.time() + secs
    while time.time() < end:
        if page.evaluate(js):
            return True
        time.sleep(0.1)
    return False


ALL_LOADED = "(function (sel) { var l = document.querySelectorAll(sel); return l.length > 0 && Array.prototype.every.call(l, function (i) { return i.complete && i.naturalWidth > 0; }); })"


def check(name, problems):
    print(("FAIL  " if problems else "PASS  ") + name + ("  -> " + "; ".join(problems) if problems else ""))
    results.append(not problems)


def journey(w, start, label):
    """Shop -> checkout (shows, QR, mascot once paid) -> shop link -> browser Back."""
    EBP, SHOP = w.ebp.origin, w.shop.origin
    w.ebp.status_calls = 0
    p = w.page()
    docs = []
    p.on("response", lambda r: docs.append(r) if r.url.startswith(f"{EBP}/i/{INV}") and r.request.resource_type == "document" else None)
    p.goto(SHOP + start)
    p.wait_for_url(f"{EBP}/i/{INV}", timeout=8000)
    pr = []
    hdr = {k.lower(): v for k, v in docs[-1].headers.items()} if docs else {}
    for k in ("cross-origin-opener-policy", "cross-origin-resource-policy"):
        if hdr.get(k) != "same-origin": pr.append(f"the checkout page lacks {k}: same-origin (saw {hdr.get(k)})")
    if not until(p, ALL_LOADED + "('#qr img')", 5): pr.append("the QR picture did not appear and load")
    if not until(p, "!!document.querySelector('#mascot') && !document.querySelector('#mascot').classList.contains('hidden')", 15):
        pr.append("the page never showed the mascot after payment")
    # The pictures start loading when the mascot is shown, so give them a moment: a picture that is
    # still blocked after 5 seconds is a failure, one that is merely slow is not.
    if not until(p, ALL_LOADED + "('#mascot img')", 5):
        pr.append("the mascot pictures did not load: " + str(p.evaluate("Array.prototype.map.call(document.querySelectorAll('#mascot img'), function (i) { return [i.src.slice(-24), i.complete, i.naturalWidth]; })")))
    if "paid" not in p.inner_text("#status").lower(): pr.append("the page should say paid: " + p.inner_text("#status"))
    pr += [f"console: {m}" for m in complaints(w)] + [f"page error: {e}" for e in w.errors]
    check(f"{label}: the checkout shows, the QR and the mascot load, nothing complains", pr)

    pr = []
    href = p.get_attribute("#back-link", "href")
    if href != SHOP + "/order/7": pr.append(f"the back-to-shop link should point at the shop, is {href}")
    p.click("#back-link"); p.wait_for_url(SHOP + "/order/7")
    if "The shop" not in p.inner_text("body"): pr.append("the shop page should load after the link")
    p.go_back(); p.wait_for_timeout(600)
    if not p.url.startswith(f"{EBP}/i/{INV}"): pr.append(f"Back should return to the checkout, is on {p.url}")
    elif not p.inner_text("#status").strip(): pr.append("the checkout should show again after Back")
    pr += [f"console: {m}" for m in complaints(w)]
    check(f"{label}: back to the shop by the link, and the browser's Back button returns to the checkout", pr)
    p.close()


EMBED_JS = """async ([origin, v]) => {
    var r = {};
    var load = function (tag, attr, url, extra) {
        return new Promise(function (ok) {
            var e = document.createElement(tag); e.onload = function () { ok('loaded'); }; e.onerror = function () { ok('blocked'); };
            if (extra) for (var k in extra) e[k] = extra[k];
            e[attr] = url; document.head.appendChild(e);
            setTimeout(function () { ok('timeout'); }, 4000);
        });
    };
    r.image = await load('img', 'src', origin + '/assets/mascot/dj.png?v=' + v);
    r.script = await load('script', 'src', origin + '/assets/checkout.js?v=' + v);
    r.style = await load('link', 'href', origin + '/assets/checkout.css?v=' + v, {rel: 'stylesheet'});
    try { await fetch(origin + '/i/inv_cors1/json?v=' + v, {mode: 'no-cors'}); r.noCors = 'readable'; } catch (e) { r.noCors = 'blocked'; }
    try { await fetch(origin + '/i/inv_cors1/json?v=' + v); r.cors = 'readable'; } catch (e) { r.cors = 'blocked'; }
    return r;
}"""


def main():
    with sync_playwright() as pw:
        # 1-4. The customer's journey, both ways the shop can send them.
        w = World(pw, paid_after=1)
        journey(w, "/redirect", "shop redirects (HTTP 302)")
        w.close()
        w = World(pw, paid_after=1)
        journey(w, "/script", "shop's script navigates")
        w.close()

        # 5. The page's own work on its own origin.
        w = World(pw, paid_after=99)
        EBP = w.ebp.origin
        p2 = w.page(); p2.goto(EBP + "/blob-demo")
        pr = []
        out = p2.evaluate("""async (origin) => {
            var r = {};
            r.fetch = (await fetch('/i/inv_cors1/json')).status;
            var u = URL.createObjectURL(new Blob(['a,b\\n1,2\\n'], {type: 'text/csv'}));
            r.blob = u.indexOf('blob:' + origin) === 0;
            var c = document.createElement('canvas'); c.width = 20; c.height = 20; c.getContext('2d').fillRect(0, 0, 10, 10);
            r.canvas = c.toDataURL('image/png').length > 50;
            r.canvasBlob = await new Promise(function (ok) { c.toBlob(function (b) { ok(b ? b.size : 0); }, 'image/png'); });
            var a = document.createElement('a'); a.href = u; a.download = 'x.csv'; document.body.appendChild(a); a.click();
            r.sameOriginImage = await new Promise(function (ok) { var i = new Image(); i.onload = function () { ok(true); }; i.onerror = function () { ok(false); }; i.src = '/assets/mascot/dj.png'; });
            return r;
        }""", EBP)
        if out["fetch"] != 200: pr.append(f"its own server call failed: {out['fetch']}")
        if not out["blob"]: pr.append("a blob address should be made on the page's own origin")
        if not out["canvas"] or not out["canvasBlob"]: pr.append("a canvas picture should be readable (invoice pictures)")
        if not out["sameOriginImage"]: pr.append("its own picture should load under same-origin")
        pr += [f"console: {m}" for m in complaints(w)]
        check("the page's own work (server calls, blob download, canvas picture, own pictures) is untouched", pr)

        # 6. The protection is real: another website cannot embed or read our files.
        s = w.page(); s.goto(w.shop.origin + "/plain")
        pr = []
        out = s.evaluate(EMBED_JS, [EBP, 'a'])
        for k in ("image", "script", "style"):
            if out[k] != "blocked": pr.append(f"another website should not be able to embed our {k} (got {out[k]})")
        if out["noCors"] != "blocked": pr.append("a no-cors request from another website should be blocked")
        if out["cors"] != "blocked": pr.append("a plain request from another website should be blocked")
        check("another website cannot embed our picture, script or style sheet, or read our answers", pr)

        # 6b. The control: with the headers taken off (and nothing else changed), the image embed DOES work,
        # so the "blocked" above is the headers' doing and this test could tell if they were missing.
        pr = []
        w.ebp.answer = lambda path, site: ebp_answer(path, site, headers={})
        s2 = w.page(); s2.goto(w.shop.origin + "/plain2")
        ctl = s2.evaluate(EMBED_JS, [EBP, 'b'])
        if ctl["image"] != "loaded": pr.append(f"control: without the headers the picture should load (got {ctl['image']})")
        if ctl["script"] != "loaded": pr.append(f"control: without the headers the script should load (got {ctl['script']})")
        w.ebp.answer = ebp_answer
        check("control: without the headers another website can embed our picture and script (so the test above can tell)", pr)

        # 6c. The same EBP under a second name (the own address next to the backup address): the checkout
        # works on either, and each name's page only uses its own files.
        pr = []
        w.ebp.status_calls = 0; w.ebp.paid_after = 99
        for label, origin in (("first name", EBP), ("second name", w.ebp_alias)):
            q = w.page(); q.goto(f"{origin}/i/{INV}")
            if not until(q, ALL_LOADED + "('#qr img')", 5): pr.append(f"{label}: the QR picture did not appear and load")
            if "Waiting for your payment" not in q.inner_text("#status"): pr.append(f"{label}: the checkout should show: {q.inner_text('#status')}")
            others = q.evaluate("performance.getEntriesByType('resource').map(function (e) { return e.name; }).filter(function (n) { return n.indexOf(location.origin) !== 0 && n.indexOf('data:') !== 0; })")
            if others: pr.append(f"{label}: the page loaded things from another origin: {others}")
            q.close()
        pr += [f"console: {m}" for m in complaints(w)]
        check("the same EBP under two names (own address and backup address): the checkout works on both, using only its own files", pr)

        # 7. A popup opened by the shop onto EBP: the page still works, the link back is cut.
        pr = []
        with s.expect_popup() as pop:
            s.evaluate("(u) => { window.__w = window.open(u, '_blank'); }", EBP + f"/i/{INV}")
        po = pop.value; po.wait_for_load_state()
        if not until(po, "!!document.querySelector('#status') && document.querySelector('#status').textContent.length > 0", 8): pr.append("the popup never showed the checkout")
        if po.evaluate("window.opener") is not None: pr.append("the popup should have no handle back to the shop (opener policy)")
        if not s.evaluate("window.__w === null || window.__w.closed"): pr.append("the shop should not keep a live handle on the popup")
        if "Waiting for your payment" not in po.inner_text("#status"): pr.append("the checkout should still work in a popup: " + po.inner_text("#status"))
        check("a popup opened by another website still shows the checkout, with its link back cut", pr)
        w.close()

    # 8. Nothing of ours opens popups, or new tabs without "noopener" (what the opener policy would change).
    pr = []
    files = [os.path.join(ROOT, "assets", f) for f in os.listdir(os.path.join(ROOT, "assets")) if f.endswith((".js", ".html"))]
    plugin = os.path.join(ROOT, "integrations", "woocommerce", "ebp-bitcoin")
    for dp, _, fs in os.walk(plugin):
        files += [os.path.join(dp, f) for f in fs if f.endswith((".js", ".php"))]
    for fn in files:
        text = open(fn, encoding="utf-8", errors="ignore").read()
        rel = os.path.relpath(fn, ROOT)
        if re.search(r"window\.open\s*\(|\.opener\b", text): pr.append(f"{rel} opens a popup or uses window.opener")
        for ln, line in enumerate(text.splitlines(), 1):
            if re.search(r'target\s*(=|:)\s*["\']_blank', line) or 'target="_blank"' in line:
                if "noopener" not in line: pr.append(f"{rel}:{ln} opens a new tab without noopener")
    check("our own code opens no popups, and every new tab uses noopener", pr)
    return all(results)


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
