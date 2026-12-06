#!/usr/bin/env python3
"""Checkout page states, with the server mocked (no ebp binary needed).

Loads assets/checkout.html in a phone-sized browser and feeds it every answer the
server can give (pending, paid, overpaid, underpaid, expired, cancelled,
not found, connection errors, hostile text) and checks what the customer
sees: the right message, the pay details hidden once a payment is finished, no
script errors, no sideways scrolling.  Run: python3 tests/e2e/checkout_states.py
"""
import json, os, sys, time
from playwright.sync_api import sync_playwright
from page_assets import HEADERS, serve_asset, watch_csp

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
HTML = open(os.path.join(ROOT, "assets", "checkout.html")).read()
QR = open(os.path.join(ROOT, "assets", "qr.js")).read()
ORIGIN = "http://ebp.test"
X = "<img src=x onerror=window.__xss=1>"


def invoice(**kw):
    d = {"return_url": "https://shop.example/order/7", "store_name": "Test Shop", "status": "pending",
         "amount_sats": 1500, "fiat_currency": "USD", "fiat_amount": "1.00",
         "ark_address": "tark1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq",
         "expires_at_unix": int(time.time()) + 600, "lightning": None, "test_mode": True}
    d.update(kw)
    return d


def run_case(pw, name, json_resp, statuses, checks, width=360, json_delay_ms=0, inv_id="inv_test", init_js=None):
    """json_resp: dict, 404, or 'abort'. statuses: list of dicts / codes / 'abort', used in order, last repeats."""
    b = pw.chromium.launch()
    ctx = b.new_context(viewport={"width": width, "height": 780})
    p = ctx.new_page()
    errs = []
    p.on("pageerror", lambda e: errs.append(str(e)))
    watch_csp(p, errs)
    seen = {"n": 0}

    def handler(route):
        path = route.request.url[len(ORIGIN):].split("?")[0]
        if serve_asset(route, path):
            return
        if path == "/assets/qr.js":
            return route.fulfill(status=200, content_type="application/javascript", body=QR)
        if path.startswith("/assets/mascot/"):
            fn = os.path.join(ROOT, "assets", "mascot", os.path.basename(path))
            if os.path.isfile(fn):
                return route.fulfill(status=200, content_type="image/png", body=open(fn, "rb").read())
            return route.fulfill(status=404, body="")
        if path == "/brand/logo":
            if "v=missing" in route.request.url:
                return route.fulfill(status=404, body="")
            return route.fulfill(status=200, content_type="image/png", body=open(os.path.join(ROOT, "assets", "mascot", "lifter.png"), "rb").read())
        if path.endswith("/json"):
            if json_resp == "abort":
                return route.abort()
            if json_resp == 404:
                return route.fulfill(status=404, content_type="application/json", body='{"error":{"message":"not found"}}')
            return route.fulfill(status=200, content_type="application/json", body=json.dumps(json_resp))
        if path.endswith("/status"):
            i = min(seen["n"], len(statuses) - 1)
            seen["n"] += 1
            r = statuses[i]
            if r == "abort":
                return route.abort()
            if isinstance(r, int):
                return route.fulfill(status=r, content_type="text/plain", body="oops")
            return route.fulfill(status=200, content_type="application/json", body=json.dumps(r))
        return route.fulfill(status=200, content_type="text/html", body=HTML, headers=HEADERS)

    if json_delay_ms:
        # Hold only the payment-details answer inside the page, so the status answer lands first.
        p.add_init_script("""(function(){var f=window.fetch;window.fetch=function(u){
          var r=f.apply(this,arguments);
          return /\\/json(\\?|$)/.test(String(u)) ? r.then(function(x){return new Promise(function(ok){setTimeout(function(){ok(x)},%d)})}) : r;
        };})();""" % json_delay_ms)
    if init_js:
        p.add_init_script(init_js)
    p.route(ORIGIN + "/**", handler)
    p.goto(ORIGIN + "/i/" + inv_id)
    p.wait_for_timeout(1500)
    api = {
        "status": lambda: p.inner_text("#status"),
        "card": lambda: p.is_visible("#pay-card"),
        "back": lambda: p.inner_text("#back-link") if p.is_visible("#back") else "",
        "overflow": lambda: p.evaluate("document.documentElement.scrollWidth - window.innerWidth"),
        "page": p,
    }
    problems = []
    try:
        checks(api, problems)
    except Exception as e:  # noqa: BLE001
        problems.append(f"check crashed: {e}")
    if errs:
        problems.append(f"script errors: {errs}")
    if api["overflow"]() > 0:
        problems.append(f"page scrolls sideways by {api['overflow']()}px")
    if p.evaluate("window.__xss||0"):
        problems.append("hostile text ran as script")
    b.close()
    print(("FAIL  " if problems else "PASS  ") + name + ("  -> " + "; ".join(problems) if problems else ""))
    return not problems


def has(api, problems, what, text, in_=None):
    got = api["status"]() if in_ is None else in_
    if text.lower() not in got.lower():
        problems.append(f"{what}: wanted '{text}', saw '{got[:90]}'")


def main():
    ok = True
    with sync_playwright() as pw:
        def c_pending(a, pr):
            has(a, pr, "waiting message", "Waiting for your payment")
            if not a["card"](): pr.append("pay details must be visible while pending")

        def c_paid(a, pr):
            has(a, pr, "paid message", "Paid. Thank you")
            if a["card"](): pr.append("pay details must go away once paid")
            # The first paint says "Back to <shop>"; the label turns into "Done" when the
            # status poll lands. Wait for it instead of reading at once (slow CI flaked).
            try:
                a["page"].wait_for_function(
                    "() => document.getElementById('back-link').textContent.indexOf('Done') >= 0",
                    timeout=6000)
            except Exception:  # noqa: BLE001  the check below reports what was there
                pass
            has(a, pr, "return link", "Done", a["back"]())

        def c_over(a, pr):
            has(a, pr, "overpaid message", "little extra")
            if a["card"](): pr.append("pay details must go away once paid")

        def c_under(a, pr):
            has(a, pr, "underpaid message", "part of your payment")
            if not a["card"](): pr.append("pay details stay while part-paid")

        def wait_back_link(a):
            # The first paint shows "Back to <shop>"; the next status poll adds
            # "to try again". Wait for it instead of guessing a delay (a slow CI
            # machine made a fixed wait flaky).
            try:
                a["page"].wait_for_function(
                    "() => document.getElementById('back-link').textContent.indexOf('try again') >= 0",
                    timeout=6000)
            except Exception:  # noqa: BLE001  the check below reports what was there
                pass

        def c_expired(a, pr):
            wait_back_link(a)
            has(a, pr, "expired message", "expired")
            if a["card"](): pr.append("pay details must go away once expired")
            has(a, pr, "back link", "try again", a["back"]())

        def c_cancelled(a, pr):
            wait_back_link(a)
            has(a, pr, "cancelled message", "cancelled")
            if a["card"](): pr.append("pay details must go away once cancelled")
            has(a, pr, "back link", "try again", a["back"]())

        def c_nf(a, pr):
            has(a, pr, "not found message", "could not find")

        def c_net(a, pr):
            has(a, pr, "connection message", "check your connection")

        def c_recover(a, pr):
            a["page"].wait_for_timeout(4500)
            has(a, pr, "recovers after errors", "Paid. Thank you")

        def c_evil(a, pr):
            if a["back"]() and "javascript" in a["page"].get_attribute("#back-link", "href").lower():
                pr.append("a javascript: link was followed")
            has(a, pr, "shows the store name as text", X, a["page"].inner_text("#store-name"))

        BOLT = "lntbs1500n1pfakeinvoicefakeinvoicefakeinvoice"

        def copied(a):
            """Click Copy and return what would have gone to the clipboard."""
            pg = a["page"]
            pg.evaluate("window.__copied = null; Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: function (t) { window.__copied = t; return Promise.resolve(); } } })")
            pg.click("#copy-btn")
            pg.wait_for_timeout(100)
            return pg.evaluate("window.__copied")

        def shown(a):
            return a["page"].text_content("#address").strip()

        def c_ln_first(a, pr):
            pg = a["page"]
            if shown(a) != BOLT: pr.append(f"Lightning invoice should be shown first, saw {shown(a)[:50]}")
            if copied(a) != BOLT: pr.append("Copy should copy the Lightning invoice")
            has(a, pr, "says which way is shown", "Paying with Lightning", pg.inner_text("#method"))
            if not pg.is_visible("#ln-fee"): pr.append("the Lightning fee note should be visible without opening anything")
            has(a, pr, "fee note", "3 sats", pg.inner_text("#ln-fee"))
            has(a, pr, "fee note says what the wallet will show", "wallet will show 1,503 sats", pg.inner_text("#ln-fee"))
            if not pg.is_visible("#open-wallet"): pr.append("Lightning needs the 'Open in my wallet app' button")
            if pg.get_attribute("#open-wallet", "href") != "lightning:" + BOLT: pr.append("the wallet button should open the Lightning invoice")
            # Two choices as a switch at the top of the payment box, Lightning first, both always there.
            # Nothing else: no tabs, no combined code, no regular Bitcoin.
            if not pg.is_visible("#ark-choice"): pr.append("the two choices must be visible")
            has(a, pr, "first choice is labelled Lightning (fast)", "Lightning (fast)", pg.inner_text("#pick-ln"))
            has(a, pr, "second choice is labelled Ark (also fast)", "Ark (also fast)", pg.inner_text("#pick-ark"))
            if pg.evaluate("document.getElementById('pick-ln').getBoundingClientRect().left") >= pg.evaluate("document.getElementById('pick-ark').getBoundingClientRect().left"): pr.append("Lightning must come first (left)")
            if pg.evaluate("document.getElementById('ark-choice').getBoundingClientRect().bottom") > pg.evaluate("document.getElementById('qr').getBoundingClientRect().top"): pr.append("the switch belongs above the QR code")
            if pg.get_attribute("#pick-ln", "aria-checked") != "true" or "on" not in (pg.get_attribute("#pick-ln", "class") or "").split(): pr.append("Lightning starts selected, with its check")
            if pg.get_attribute("#pick-ark", "aria-checked") != "false": pr.append("Ark starts unselected")
            if pg.evaluate("getComputedStyle(document.getElementById('pick-ln')).backgroundColor") == pg.evaluate("getComputedStyle(document.getElementById('pick-ark')).backgroundColor"): pr.append("the selected choice must look different")
            if pg.query_selector("#other") or pg.query_selector(".tabs"): pr.append("there is no 'Other ways to pay' menu or tabs any more")
            body = pg.inner_text("body").lower()
            for gone in ("regular bitcoin (slower)", "one code, any wallet", "one code for any wallet"):
                if gone in body: pr.append(f"'{gone}' must not be offered")
            pg.click("#pick-ark")
            if not shown(a).startswith("tark1"): pr.append("Ark address should show after choosing Ark")
            if not pg.is_visible("#pick-ln"): pr.append("Lightning stays on screen while Ark is selected, so the customer can switch back")
            if pg.get_attribute("#pick-ark", "aria-checked") != "true" or pg.get_attribute("#pick-ln", "aria-checked") != "false": pr.append("the check moves to Ark")
            pg.click("#pick-ark"); pg.wait_for_timeout(50)
            if not shown(a).startswith("tark1"): pr.append("tapping the selected choice again changes nothing")
            if copied(a) != shown(a): pr.append("Copy should follow Ark")
            if pg.is_visible("#ln-fee"): pr.append("the Lightning fee note should hide on Ark")
            if pg.is_visible("#open-wallet"): pr.append("Ark has no wallet link, so the button hides")
            if not pg.is_visible("#ark-amount"): pr.append("Ark must show the 'type this amount' box")
            has(a, pr, "Ark amount box says the sats", "1,500 sats", pg.inner_text("#ark-amount"))
            has(a, pr, "Ark amount box says to type it", "type exactly", pg.inner_text("#ark-amount"))
            if pg.evaluate("parseFloat(getComputedStyle(document.getElementById('ark-sats')).fontSize)") < 30: pr.append("the Ark amount must be big")
            pg.evaluate("window.__copied = null"); pg.click("#copy-ark-amount"); pg.wait_for_timeout(100)
            if pg.evaluate("window.__copied") != "1500": pr.append(f"'Copy amount' should copy 1500, saw {pg.evaluate('window.__copied')}")
            pg.click("#pick-ln")
            if pg.is_visible("#ark-amount"): pr.append("the Ark amount box belongs to Ark only")
            if shown(a) != BOLT: pr.append("choosing Lightning returns to the Lightning invoice")
            if pg.get_attribute("#pick-ln", "aria-checked") != "true" or pg.get_attribute("#pick-ark", "aria-checked") != "false": pr.append("the check moves back to Lightning")
            if copied(a) != BOLT: pr.append("Copy should follow back to Lightning")

        def c_no_ln(a, pr):
            if not shown(a).startswith("tark1"): pr.append(f"without Lightning the Ark address shows, saw {shown(a)[:40]}")
            if a["page"].is_visible("#ark-choice"): pr.append("no choices when Ark is the only way to pay")
            if a["page"].is_visible("#ln-fee"): pr.append("no fee note without Lightning")
            if not a["page"].is_visible("#ark-amount"): pr.append("Ark must show the 'type this amount' box")

        def c_usd_sats(a, pr):
            pg = a["page"]
            has(a, pr, "amount shows dollars", "1,000 sats ($0.40)", pg.inner_text("#amount"))
            has(a, pr, "sats line shows dollars", "1,000 sats ($0.40)", pg.inner_text("#sats"))
            has(a, pr, "fee note shows dollars", "3 sats (<$0.01)", pg.inner_text("#ln-fee"))

        def c_usd_shop_in_dollars(a, pr):
            pg = a["page"]
            has(a, pr, "dollar shop heading", "USD 1.00", pg.inner_text("#amount"))
            if "$" in pg.inner_text("#sats"): pr.append("a shop that prices in dollars needs no second dollar figure")

        def c_usd_euro_shop(a, pr):
            has(a, pr, "euro shop sats line", "about 1,500 sats ($1.32)", a["page"].inner_text("#sats"))

        def c_usd_unknown(a, pr):
            pg = a["page"]
            if "$" in pg.inner_text("#amount") or "(" in pg.inner_text("#sats"): pr.append("no dollars when the price is unknown")


        TOPUP = {"status": "underpaid", "amount_sats": 1500, "received_sats": 600, "remaining_sats": 900,
                 "topup_window_open": True, "topup_closes_at_unix": int(time.time()) + 600}
        TOPUP_INV = dict(lightning={"bolt11": BOLT, "fee_estimate_sat": 3})

        def c_topup(a, pr):
            pg = a["page"]
            has(a, pr, "part-paid headline", "Part paid: 900 sats to go")
            has(a, pr, "overpay guard", "Don't send the full amount again")
            if not a["card"](): pr.append("pay details stay visible during a top-up")
            has(a, pr, "headline shows only what is missing", "900 sats to go", pg.inner_text("#amount"))
            has(a, pr, "received line", "600 sats of 1,500 sats received", pg.inner_text("#sats"))
            has(a, pr, "countdown is the top-up window", "Time left to send the rest", pg.inner_text("#countdown"))
            if pg.is_visible("#ark-choice"): pr.append("a Lightning invoice carries the full amount, so the choices are hidden during a top-up")
            if pg.is_visible("#open-wallet"): pr.append("no Lightning link during a top-up")
            if not shown(a).startswith("tark1"): pr.append(f"the Ark address should be shown, saw {shown(a)[:30]}")
            has(a, pr, "top-up Ark box shows only what is still missing", "900 sats", pg.inner_text("#ark-amount"))
            if "1,500" in pg.inner_text("#ark-amount"): pr.append("the top-up box must not show the full price")
            has(a, pr, "says what to type", "type in 900 sats.", pg.inner_text("#method"))

        def c_topup_lapsed(a, pr):
            has(a, pr, "lapsed headline", "the rest didn't come in time")
            has(a, pr, "reference", "inv_test")
            if a["card"](): pr.append("no pay details once the top-up window has closed")
            if "send" in a["status"]().lower().replace("send exactly", "") and "full amount" in a["status"]().lower(): pr.append("must not ask for more money")
            has(a, pr, "headline back to the total", "1,500 sats", a["page"].inner_text("#amount") + " " + a["page"].inner_text("#sats"))

        def c_offline_expired(a, pr):
            a["page"].wait_for_timeout(3500)
            has(a, pr, "expired while offline", "Don't send money to it")
            if a["card"](): pr.append("a dead QR must not stay payable when we cannot reach the server")

        def c_offline_expired_recovers(a, pr):
            a["page"].wait_for_timeout(5000)
            if not a["card"](): pr.append("the server's answer (still open) must win over the local clock")
            has(a, pr, "waiting text is back", "Waiting for your payment")

        def c_lost(a, pr):
            a["page"].wait_for_timeout(1200)
            has(a, pr, "connection lost", "Can't reach the store's server")
            has(a, pr, "advice", "before sending anything")
            if not a["card"](): pr.append("pay details stay while only the connection is lost")

        # The server holds a status request until the invoice changes. Here a request that asks
        # to wait never answers (as if nothing changes), unless the page stops it itself.
        HOLD = """(function(){var f=window.fetch;window.__st=[];window.fetch=function(u,o){var s=String(u);
          if(/\\/status/.test(s)){window.__st.push(s);if(/wait=/.test(s)){return new Promise(function(ok,no){
            if(o&&o.signal){o.signal.addEventListener('abort',function(){var e=new Error('stopped');e.name='AbortError';no(e);});}});}}
          return f.apply(this,arguments);};})();"""

        def c_held(a, pr):
            p = a["page"]
            st = p.evaluate("window.__st")
            if len(st) != 2: pr.append(f"one plain ask, then one held ask: {st}")
            elif "wait=25" not in st[1] or "seen=pending" not in st[1] or "got=0" not in st[1]:
                pr.append(f"the second ask must say what the page shows and ask to wait: {st[1]}")
            has(a, pr, "still waiting, not 'can't reach'", "Waiting for your payment")
            # Back from the wallet app: ask again at once.
            p.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
            p.wait_for_timeout(150)
            n = p.evaluate("window.__st.length")
            if n != 3: pr.append(f"coming back to the page must ask again at once: {n} asks")
            p.evaluate("window.dispatchEvent(new Event('focus'))")
            p.wait_for_timeout(150)
            if p.evaluate("window.__st.length") != 4: pr.append("focus must ask again at once too")
            has(a, pr, "a stopped ask is not a lost connection", "Waiting for your payment")

        def c_lost_clears(a, pr):
            a["page"].wait_for_timeout(5000)
            has(a, pr, "message clears when the server answers", "Waiting for your payment")

        ok &= run_case(pw, "the page asks the server to hold the next answer, and asks again at once when the customer comes back",
                       invoice(), [{"status": "pending", "received_sats": 0}], c_held, init_js=HOLD)
        cases = [
            ("pending: waiting message, pay details shown", invoice(), [{"status": "pending"}], c_pending),
            ("paid: thank-you, pay details hidden, 'Done' link", invoice(), [{"status": "paid"}], c_paid),
            ("overpaid: thank-you with a note about the extra", invoice(), [{"status": "overpaid"}], c_over),
            ("underpaid: asks the customer to contact the store", invoice(), [{"status": "underpaid"}], c_under),
            ("expired: message, pay details hidden, link back to try again", invoice(), [{"status": "expired"}], c_expired),
            ("cancelled: message, pay details hidden, link back", invoice(), [{"status": "cancelled"}], c_cancelled),
            ("unknown payment: plain 'could not find' message", 404, [{"status": "pending"}], c_nf),
            ("server unreachable: plain connection message", "abort", [{"status": "pending"}], c_net),
            ("status errors then recovery: the page keeps trying and shows paid", invoice(), [500, "abort", {"status": "paid"}], c_recover),
            ("hostile text and a javascript: link are inert", invoice(store_name=X, return_url="javascript:window.__xss=1", fiat_amount=X, amount_sats=10**18), [{"status": "pending"}], c_evil),
        ]
        cases += [
            ("Lightning is shown first; two choices (Lightning on top, Ark below) switch both ways with a check on the selected one; nothing else is offered",
             invoice(lightning={"bolt11": BOLT, "fee_estimate_sat": 3}),
             [{"status": "pending"}], c_ln_first),
            ("no Lightning invoice: Ark is the only way to pay and there are no choices", invoice(), [{"status": "pending"}], c_no_ln),
        ]
        cases += [
            ("sats-only payment shows dollars next to sats (and in the fee note)",
             invoice(fiat_currency=None, fiat_amount=None, amount_sats=1000, usd_per_btc=40000.0, lightning={"bolt11": BOLT, "fee_estimate_sat": 3}),
             [{"status": "pending"}], c_usd_sats),
            ("a shop pricing in dollars does not repeat dollars", invoice(usd_per_btc=40000.0), [{"status": "pending"}], c_usd_shop_in_dollars),
            ("a euro shop still gets the dollar figure", invoice(fiat_currency="EUR", fiat_amount="1.20", amount_sats=1500, usd_per_btc=88000.0), [{"status": "pending"}], c_usd_euro_shop),
            ("no price known: no dollars, nothing broken", invoice(fiat_currency=None, fiat_amount=None, usd_per_btc=None), [{"status": "pending"}], c_usd_unknown),
        ]
        cases += [
            ("underpaid with an open top-up window: part paid, amount missing, overpay guard, Ark only",
             invoice(**TOPUP_INV), [TOPUP], c_topup),
            ("underpaid after the window closed: honest message with a reference, no pay details",
             invoice(**TOPUP_INV), [dict(TOPUP, topup_window_open=False)], c_topup_lapsed),
            ("offline past expiry: the QR is hidden and the page says not to pay",
             invoice(expires_at_unix=int(time.time()) - 20), ["abort"], c_offline_expired),
            ("offline past expiry, then the server says still open: the server wins",
             invoice(expires_at_unix=int(time.time()) - 20), ["abort", "abort", "abort", "abort", {"status": "pending"}], c_offline_expired_recovers),
            ("two failed polls: says the connection is lost",
             invoice(), ["abort", "abort", "abort", "abort"], c_lost),
            ("the lost-connection message clears when the server answers again",
             invoice(), ["abort", "abort", "abort", {"status": "pending"}], c_lost_clears),
        ]
        for name, j, st, chk in cases:
            ok &= run_case(pw, name, j, st, chk)
        # The paid answer can beat the payment details to the page: the link must still say "Done".
        ok &= run_case(pw, "paid answer arrives before the payment details: 'Done' link still wins",
                       invoice(), [{"status": "paid"}], c_paid, json_delay_ms=700)
        ok &= run_case(pw, "cancelled answer arrives before the payment details: 'try again' link still wins",
                       invoice(), [{"status": "cancelled"}], c_cancelled, json_delay_ms=700)
        ok &= run_case(pw, "narrow phone (320 px) fits", invoice(store_name="A very long shop name " * 6), [{"status": "pending"}], c_pending, width=320)

        # Success mascot: one of ten, picked from the payment id (same hash as the page).
        def pick(i):
            h = 0
            for ch in i:
                h = (h * 31 + ord(ch)) & 0xFFFFFFFF
            return h % 10
        names = ["sir", "ufo", "fancy", "acrobat", "surfer", "lifter", "dj", "cozy", "drums", "planet"]
        ids = {}
        for n in range(20000):
            ids.setdefault(pick(f"inv_m{n}"), f"inv_m{n}")
            if len(ids) == 10:
                break
        for v, iid in sorted(ids.items()):
            def c_mascot(a, pr, v=v):
                pg = a["page"]
                if not pg.is_visible("#mascot"): pr.append("the mascot must show once paid")
                if pg.get_attribute("#mascot", "data-v") != names[v]: pr.append(f"expected the {names[v]} mascot, saw {pg.get_attribute('#mascot', 'data-v')}")
                bad = pg.evaluate("Array.prototype.filter.call(document.querySelectorAll('#mascot img'), function (i) { return !(i.complete && i.naturalWidth > 0); }).length")
                if bad: pr.append(f"{bad} mascot picture(s) did not load")
                if pg.evaluate("document.querySelectorAll('#mascot img').length") < 1: pr.append("no mascot pictures")
                srcs = pg.evaluate("Array.prototype.map.call(document.querySelectorAll('#mascot img'), function (i) { return new URL(i.src).pathname; })")
                if any(not s_.startswith("/assets/mascot/") for s_ in srcs): pr.append(f"mascot loads something else: {srcs}")
                has(a, pr, "paid message still shown", "Paid. Thank you")
            ok &= run_case(pw, f"paid: the {names[v]} mascot shows, its pictures load and are the built-in ones",
                           invoice(), [{"status": "paid"}], c_mascot, inv_id=iid)
        def c_nomascot(a, pr):
            if a["page"].is_visible("#mascot"): pr.append("the mascot must stay hidden until paid")
        ok &= run_case(pw, "pending: no mascot yet", invoice(), [{"status": "pending"}], c_nomascot)
        def c_nomascot_exp(a, pr):
            if a["page"].is_visible("#mascot"): pr.append("the mascot must not show on an expired payment")
        ok &= run_case(pw, "expired: no mascot", invoice(status="expired"), [{"status": "expired"}], c_nomascot_exp)

        # The shop's own look: logo and accent colour, set in Settings on the payment server.
        def c_brand(a, pr):
            pg = a["page"]; pg.wait_for_timeout(300)
            if not pg.is_visible("#store-logo"): pr.append("the shop's logo shows next to its name")
            elif not pg.evaluate("(function(){var i=document.getElementById('store-logo');return i.complete&&i.naturalWidth>0&&new URL(i.src).pathname==='/brand/logo'&&i.getBoundingClientRect().height>=60})()"):
                pr.append("the logo loads from this server at a readable size (>= 60px tall)")
            if pg.is_visible("header .dot"): pr.append("the logo takes the place of the orange dot")
            acc = pg.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()")
            if acc != "#1a3f8f": pr.append(f"the shop's colour is used: {acc!r}")
            on = pg.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--on-accent').trim()")
            if on != "#ffffff": pr.append(f"text on a dark colour turns white so it stays readable: {on!r}")
        ok &= run_case(pw, "brand: the shop's logo and colour are shown, text stays readable",
                       invoice(brand={"accent": "#1a3f8f", "logo": "/brand/logo?v=abc123"}), [{"status": "pending"}], c_brand)
        def c_brand_bad(a, pr):
            pg = a["page"]; pg.wait_for_timeout(400)
            if pg.locator("#store-logo").count(): pr.append("a logo that does not load is removed")
            if not pg.is_visible("header .dot"): pr.append("the dot comes back when the logo is missing")
            acc = pg.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()")
            if acc != "#ff8a00": pr.append(f"an odd colour is ignored: {acc!r}")
            if pg.evaluate("document.querySelectorAll('img[src*=\"evil\"]').length"): pr.append("only a logo from this server is used")
        ok &= run_case(pw, "brand: a missing logo or an odd colour leaves the standard look",
                       invoice(brand={"accent": "red;background:url(x)", "logo": "/brand/logo?v=missing"}), [{"status": "pending"}], c_brand_bad)
        def c_auto_ret(a, pr):
            pg = a["page"]; pg.wait_for_timeout(400)
            if not pg.is_visible("#first-time-help"): pr.append("checkout has the 3-step beginner guide")
            if not pg.is_visible("#auto-return") or "Returning to" not in pg.inner_text("#auto-return"):
                pr.append("paid checkout with return_url shows a gentle return countdown")
            pg.click("#stay-here"); pg.wait_for_timeout(150)
            if pg.is_visible("#auto-return"): pr.append("clicking Stay on this page cancels the countdown")
        ok &= run_case(pw, "paid: gentle auto-return countdown can be cancelled with Stay",
                       invoice(), [{"status": "paid"}], c_auto_ret)
        def c_no_auto_ret_overpaid(a, pr):
            pg = a["page"]; pg.wait_for_timeout(400)
            if pg.is_visible("#auto-return"): pr.append("overpaid must not auto-return before the customer reads the note")
        ok &= run_case(pw, "overpaid: no auto-return countdown",
                       invoice(), [{"status": "overpaid"}], c_no_auto_ret_overpaid)
        ok &= run_case(pw, "brand: a logo from another site is never loaded",
                       invoice(brand={"accent": None, "logo": "https://evil.example/brand/logo"}), [{"status": "pending"}], c_brand_bad)
        def c_nobrand(a, pr):
            pg = a["page"]; pg.wait_for_timeout(300)
            if pg.locator("#store-logo").count() or not pg.is_visible("header .dot"): pr.append("no brand set: the standard look")
        ok &= run_case(pw, "brand: none set (or an older server) keeps the standard look", invoice(), [{"status": "pending"}], c_nobrand)
    sys.exit(0 if ok else 1)


main()
