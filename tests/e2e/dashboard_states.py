#!/usr/bin/env python3
"""Admin page behaviours, with the server mocked (no ebp binary needed).

Checks: the in-page confirmation on destructive buttons (and that nothing happens
until it is confirmed), the "Password changed" message, the "Forgot your password?"
link, retry buttons when a card cannot load, real links to the guides, and that
problem messages are announced.  Run: python3 tests/e2e/dashboard_states.py
"""
import json, os, sys
from playwright.sync_api import sync_playwright
from page_assets import HEADERS, serve_asset, watch_csp

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
HTML = open(os.path.join(ROOT, "assets", "dashboard.html")).read()
QR = open(os.path.join(ROOT, "assets", "qr.js")).read()
ORIGIN = "http://ebp.test"


def run_case(pw, name, handler_for, checks):
    b = pw.chromium.launch()
    ctx = b.new_context(viewport={"width": 390, "height": 844})
    p = ctx.new_page()
    errs, calls = [], []
    p.on("pageerror", lambda e: errs.append(str(e)))
    watch_csp(p, errs)
    p.add_init_script("window.confirm = function () { window.__nativeConfirm = true; return false; };")
    # The test address is plain http, where browsers hide passkeys; stand in for them,
    # and answer "add" the way a cancelled prompt does.
    p.add_init_script("""
      window.PublicKeyCredential = window.PublicKeyCredential || function () {};
      if (!navigator.credentials) {
        var buf = function (n) { return new Uint8Array([n, n + 1]).buffer; };
        Object.defineProperty(navigator, "credentials", { configurable: true, value: {
          create: function () { return Promise.reject(Object.assign(new Error("test"), { name: "NotAllowedError" })); },
          get: function () {
            window.__pkGets = (window.__pkGets || 0) + 1;
            if (window.__pkCancel) return Promise.reject(Object.assign(new Error("test"), { name: "NotAllowedError" }));
            return Promise.resolve({ id: "AAAA", response: { clientDataJSON: buf(1), authenticatorData: buf(3), signature: buf(5) } });
          } } });
      }""")

    def handler(route):
        req = route.request
        path = req.url[len(ORIGIN):].split("?")[0]
        if path in ("/admin", "/admin/"):
            return route.fulfill(status=200, content_type="text/html", body=HTML, headers=HEADERS)
        if serve_asset(route, path):
            return
        if path == "/assets/qr.js":
            return route.fulfill(status=200, content_type="application/javascript", body=QR)
        try: body = req.post_data
        except Exception: body = None  # a picture is not text
        calls.append((req.method, path, body))
        out = handler_for(path, req, calls)
        if out is None:
            return route.fulfill(status=200, content_type="application/json", body="{}")
        code, body = out
        if isinstance(body, bytes):
            return route.fulfill(status=code, content_type="image/png", body=body)
        return route.fulfill(status=code, content_type="application/json", body=json.dumps(body))

    p.route(ORIGIN + "/**", handler)
    p.goto(ORIGIN + "/admin")
    p.wait_for_timeout(500)
    problems = []
    try:
        checks(p, problems, calls)
    except Exception as e:  # noqa: BLE001
        problems.append(f"check crashed: {e}")
    if errs:
        problems.append(f"script errors: {errs}")
    if p.evaluate("window.__nativeConfirm||false"):
        problems.append("the browser's own confirm() box was used")
    b.close()
    print(("FAIL  " if problems else "PASS  ") + name + ("  -> " + "; ".join(problems) if problems else ""))
    return not problems


def want(pr, what, got, text):
    if text.lower() not in (got or "").lower():
        pr.append(f"{what}: wanted '{text}', saw '{(got or '')[:100]}'")


def signed_in(path, req, calls, **over):
    if path == "/admin/session":
        return 200, {"authenticated": True, "csrf": "tok", "password_set": True}
    if path == "/api/v1/admin/status":
        return 200, {"checks": [], "counters": {}, "wallet": {}, "mode": "test", "usd_per_btc": 67000}
    return None


def count(calls, method, path):
    return len([c for c in calls if c[0] == method and c[1] == path])


def main():
    ok = True
    with sync_playwright() as pw:
        def hooks_handler(path, req, calls):
            if path == "/api/v1/stores/webhook":
                return 200, {"webhook_secret": "whsec_NEW"}
            if path == "/api/v1/stores/rotate-key":
                return 200, {"api_key": "ebp_NEWKEY"}
            return signed_in(path, req, calls)

        def c_confirms(p, pr, calls):
            p.click('#tabs button[data-v="hooks"]')
            p.fill("#hook-url", "https://shop.example/wc-api/ebp")
            # signing secret
            p.click("#hook-rotate")
            want(pr, "title", p.inner_text("#dlg-title"), "Make a new signing secret?")
            want(pr, "names the other website", p.inner_text("#dlg-body"), "WooCommerce site")
            if p.evaluate("document.activeElement.textContent") != "Keep current": pr.append("focus should start on the safe button")
            p.click("#dlg-back button:text-is(\"Keep current\")")
            if p.is_visible("#dlg-back"): pr.append("dialog should close")
            p.wait_for_timeout(100)
            if count(calls, "PUT", "/api/v1/stores/webhook"): pr.append("nothing may be sent before confirming")
            p.click("#hook-rotate"); p.keyboard.press("Escape")
            if p.is_visible("#dlg-back"): pr.append("Escape should cancel")
            p.click("#hook-rotate"); p.click("#dlg-back button:text-is(\"Make new secret\")"); p.wait_for_timeout(200)
            sent = [c for c in calls if c[1] == "/api/v1/stores/webhook" and c[0] == "PUT"]
            if len(sent) != 1 or "rotate_secret" not in (sent[0][2] or ""): pr.append(f"confirmed rotate should send once, saw {sent}")
            # turn off
            p.click("#hook-off")
            want(pr, "off title", p.inner_text("#dlg-title"), "Turn off payment notifications?")
            want(pr, "off says orders stay unpaid", p.inner_text("#dlg-body"), "paid orders there will stay unpaid")
            p.click("#dlg-back button:text-is(\"Keep on\")"); p.wait_for_timeout(100)
            if count(calls, "PUT", "/api/v1/stores/webhook") != 1: pr.append("Keep on must not turn anything off")
            p.click("#hook-off"); p.click("#dlg-back .btns button:last-child"); p.wait_for_timeout(200)
            if count(calls, "PUT", "/api/v1/stores/webhook") != 2: pr.append("confirmed turn-off should send")
            # API key
            p.click("#rotate")
            want(pr, "key title", p.inner_text("#dlg-title"), "Make a new API key?")
            p.click("#dlg-back button:text-is(\"Keep current\")"); p.wait_for_timeout(100)
            if count(calls, "POST", "/api/v1/stores/rotate-key"): pr.append("key must not rotate before confirming")
            p.click("#rotate"); p.click("#dlg-back button:text-is(\"Make new key\")"); p.wait_for_timeout(200)
            if count(calls, "POST", "/api/v1/stores/rotate-key") != 1: pr.append("confirmed key rotation should send once")
            want(pr, "new key shown", p.inner_text("#newkey"), "ebp_NEWKEY")
            # emergency stop and move-now (hidden panels: click through script)
            p.evaluate("document.getElementById('ex-stop').click()")
            want(pr, "stop title", p.inner_text("#dlg-title"), "Stop the emergency withdrawal?")
            p.click("#dlg-back button:text-is(\"Keep going\")"); p.wait_for_timeout(100)
            if count(calls, "POST", "/admin/exit/cancel"): pr.append("withdrawal must not stop before confirming")
            p.evaluate("document.getElementById('ex-stop').click()"); p.click("#dlg-back .btns button:last-child"); p.wait_for_timeout(200)
            if count(calls, "POST", "/admin/exit/cancel") != 1: pr.append("confirmed stop should send")
            p.evaluate("document.getElementById('sweep-go').click()")
            want(pr, "move title", p.inner_text("#dlg-title"), "Move your money now?")
            p.click("#dlg-back button:text-is(\"Not now\")"); p.wait_for_timeout(100)
            if count(calls, "POST", "/admin/sweep"): pr.append("nothing may move before confirming")
            p.evaluate("document.getElementById('sweep-go').click()"); p.click("#dlg-back button:text-is(\"Move it\")"); p.wait_for_timeout(200)
            if count(calls, "POST", "/admin/sweep") != 1: pr.append("confirmed move should send")

        def sweep_handler(body):
            def h(path, req, calls):
                if path == "/admin/sweep" and req.method == "POST":
                    return 200, body
                return signed_in(path, req, calls)
            return h

        def c_sweep(expect_all):
            def c(p, pr, calls):
                p.evaluate("document.getElementById('sweep-go').click()"); p.click("#dlg-back button:text-is(\"Move it\")"); p.wait_for_timeout(300)
                txt = p.inner_text("#sweep-msg")
                for w in expect_all: want(pr, "move message", txt, w)
            return c

        ok &= run_case(pw, "Move now: money sent, the part locked in a renewal is named with its amount and the reason",
                       sweep_handler({"swept_sats": 968, "note": None, "held_back": [{"kind": "renewing", "sats": 804}]}),
                       c_sweep(["Sent 968 sats", "Not included:", "804 sats", "renewed by the Ark server", "locked for now", "Try again in a few minutes to move the rest."]))
        ok &= run_case(pw, "Move now: nothing free, the whole till is locked, it says how much and why",
                       sweep_handler({"swept_sats": None, "note": "The Ark server is renewing your coins right now, so they cannot be sent for a little while.", "held_back": [{"kind": "renewing", "sats": 900}]}),
                       c_sweep(["Nothing could be moved right now.", "900 sats", "locked for now", "Try again in a few minutes"]))
        ok &= run_case(pw, "Move now: Lightning still being collected and an on-chain deposit waiting for confirmations are named",
                       sweep_handler({"swept_sats": 500, "note": None, "held_back": [{"kind": "collecting", "sats": 300}, {"kind": "confirming", "sats": 50}]}),
                       c_sweep(["Sent 500 sats", "300 sats", "still being collected", "50 sats", "waiting for network confirmations"]))
        ok &= run_case(pw, "Move now: nothing held back keeps the plain messages",
                       sweep_handler({"swept_sats": 1500, "note": None, "held_back": []}),
                       c_sweep(["Sent 1,500 sats", "It can take a few minutes to arrive."]))

        def resend_handler(path, req, calls):
            if path == "/api/v1/webhook-deliveries":
                return 200, [
                    {"id": "whd_f", "event": "invoice.paid", "status": "failed", "attempts": 8, "created_at": "2026-11-17T10:00:00Z"},
                    {"id": "whd_p", "event": "invoice.paid", "status": "pending", "attempts": 0, "created_at": "2026-11-17T10:01:00Z"},
                ]
            if path == "/api/v1/webhook-deliveries/whd_f/resend":
                return 200, {"queued": True}
            return signed_in(path, req, calls)

        def c_resend(p, pr, calls):
            p.click('#tabs button[data-v="hooks"]')
            p.wait_for_timeout(300)
            buttons = p.locator("#deliveries button:text-is('Resend')")
            if buttons.count() != 1: pr.append(f"only the failed notice should offer Resend, saw {buttons.count()}")
            buttons.first.click(); p.wait_for_timeout(300)
            if count(calls, "POST", "/api/v1/webhook-deliveries/whd_f/resend") != 1: pr.append("Resend should send once")
            want(pr, "confirmation", p.inner_text("#deliveries-msg"), "Queued")

        ok &= run_case(pw, "Resend queues a failed notification and says so", resend_handler, c_resend)

        def resend_fails(path, req, calls):
            if path == "/api/v1/webhook-deliveries":
                return 200, [{"id": "whd_f", "event": "invoice.paid", "status": "failed", "attempts": 8, "created_at": "2026-11-17T10:00:00Z"}]
            if path == "/api/v1/webhook-deliveries/whd_f/resend":
                return 500, {"error": "internal error"}
            return signed_in(path, req, calls)

        def c_resend_fails(p, pr, calls):
            p.click('#tabs button[data-v="hooks"]')
            p.wait_for_timeout(300)
            p.click("#deliveries button:text-is('Resend')"); p.wait_for_timeout(300)
            want(pr, "error shown", p.inner_text("#deliveries-msg"), "Could not queue it")
            if not p.is_enabled("#deliveries button:text-is('Resend')"): pr.append("the button should work again after an error")

        ok &= run_case(pw, "a failed Resend says so and can be tried again", resend_fails, c_resend_fails)

        def upkeep_handler(path, req, calls):
            if path == "/api/v1/admin/settlements":
                if "group=upkeep" in (req.url or ""):
                    return 200, [
                        {"kind": "renew", "amount_sats": 995, "status": "failed", "detail": "the coins were not taken into a round; they will be renewed again", "destination": None, "created_at": "2026-11-17T09:27:48Z"},
                        {"kind": "renew", "amount_sats": 754, "status": "renewed", "detail": None, "destination": None, "created_at": "2026-11-15T20:06:47Z"},
                    ]
                return 200, []
            return signed_in(path, req, calls)

        def c_upkeep(p, pr, calls):
            p.wait_for_timeout(300)
            txt = p.inner_text("#upkeep")
            want(pr, "reason shown for the failed line", txt, "Why: the coins were not taken into a round")
            if txt.lower().count("why:") != 1: pr.append(f"only the failed line should say why, saw: {txt}")

        ok &= run_case(pw, "failed upkeep lines say why", upkeep_handler, c_upkeep)

        asked = []

        def acct_handler(path, req, calls):
            if path == "/api/v1/admin/exports/summary":
                return 200, {"payments": 5, "currencies": [{"code": "EUR", "payments": 3, "estimated": 2, "not_valued": 1}, {"code": "USD", "payments": 1, "estimated": 4, "not_valued": 0}], "without_price": 2}
            if path.startswith("/api/v1/admin/exports/"):
                asked.append(req.url)
                return 200, "Date,Description,Amount"
            return signed_in(path, req, calls)

        def c_acct(p, pr, calls):
            p.click('#tabs button[data-v="orders"]'); p.wait_for_timeout(300)
            p.click("#fold-acct summary"); p.wait_for_timeout(400)
            opts = p.eval_on_selector_all("#acct-cur option", "els => els.map(e => e.value)")
            if opts != ["EUR", "USD"]: pr.append(f"currencies, most used first: {opts}")
            note = p.inner_text("#acct-note")
            want(pr, "note about estimated payments", note, "2 payments were not priced in EUR")
            want(pr, "note asks the owner to check", note, "estimated value: please check")
            want(pr, "note about a payment with no price near it", note, "1 payment has no bitcoin price on record")
            p.select_option("#acct-cur", "USD")
            want(pr, "note follows the chosen currency", p.inner_text("#acct-note"), "4 payments were not priced in USD")
            if "no bitcoin price on record" in p.inner_text("#acct-note"): pr.append("USD has nothing left out, the note should not say so")
            p.select_option("#acct-cur", "EUR")
            p.select_option("#acct-dates", "intl")
            p.fill("#acct-from", "2026-11-01")
            p.click("#acct-qb"); p.wait_for_timeout(400)
            if not asked: pr.append("no file was asked for"); return
            u = asked[-1]
            for part in ("/exports/quickbooks.csv", "currency=EUR", "dates=intl", "from=2026-11-01", "tz="):
                if part not in u: pr.append(f"the request is missing {part}: {u}")
            want(pr, "download message", p.inner_text("#acct-msg"), "downloading")
            p.click("#acct-month"); p.wait_for_timeout(300)
            if "/exports/monthly.csv" not in asked[-1]: pr.append(f"monthly statement asked as {asked[-1]}")

        ok &= run_case(pw, "Payments: files for bookkeeping list the currencies, say what is left out, and ask with the chosen options", acct_handler, c_acct)

        def doctor_handler(path, req, calls):
            if path == "/api/v1/admin/doctor":
                return 200, "EASY BITCOIN PAYMENTS: DOCTOR REPORT\nVersion: 0.3.4-rc1\n"
            return signed_in(path, req, calls)

        def c_doctor(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(300)
            p.click("#fold-doctor summary"); p.wait_for_timeout(200)
            want(pr, "safe-to-share sentence", p.inner_text("#fold-doctor"), "so it is safe to share with whoever is helping you")
            want(pr, "what it leaves out", p.inner_text("#fold-doctor"), "no passwords, keys, recovery words, addresses or server name")
            if p.is_visible("#doc-text"): pr.append("the report box shows before the report is made")
            p.click("#doc-go"); p.wait_for_timeout(400)
            if not p.is_visible("#doc-text"): pr.append("the report box did not appear"); return
            want(pr, "report text", p.input_value("#doc-text"), "DOCTOR REPORT")
            if not p.is_visible("#doc-copy") or not p.is_visible("#doc-save"): pr.append("copy and download buttons missing")
            if count(calls, "POST", "/api/v1/admin/doctor"): pr.append("the report must only be read, never sent")

        ok &= run_case(pw, "Settings: get help makes the doctor report on request, shows it with copy and download, and sends nothing", doctor_handler, c_doctor)

        def sent_later_handler(path, req, calls):
            if path == "/api/v1/admin/settlements":
                if "group=upkeep" in (req.url or ""):
                    return 200, []
                return 200, [
                    {"kind": "sweep_ark", "amount_sats": 16339, "status": "broadcast", "detail": None, "destination": "ark1x", "created_at": "2026-11-24T20:36:20Z", "sent_later": False},
                    {"kind": "sweep_ark", "amount_sats": 168, "status": "waiting", "sent_later": True, "destination": "ark1x", "created_at": "2026-11-24T19:55:47Z",
                     "detail": "Only 168 sats are free, which is too small to send (the smallest payment is 330 sats)."},
                ]
            return signed_in(path, req, calls)

        def c_sent_later(p, pr, calls):
            p.wait_for_timeout(300)
            txt = p.inner_text("#sweeps")
            want(pr, "sent later pill", txt, "Sent later")
            want(pr, "plain note", txt, "went out with a later transfer")
            if "Waiting" in txt: pr.append(f"a held-back transfer that went out later must not say Waiting: {txt}")

        ok &= run_case(pw, "transfers: a held-back transfer that went out later says Sent later, not Waiting", sent_later_handler, c_sent_later)

        def five_handler(path, req, calls):
            if path == "/api/v1/admin/settlements":
                kind = "upkeep" if "group=upkeep" in (req.url or "") else "transfers"
                rows = []
                for i in range(6):
                    rows.append({"kind": "sweep_ark" if kind == "transfers" else "refresh", "amount_sats": 1001 + i, "status": "broadcast", "detail": None,
                                 "destination": "ark1x", "created_at": "2026-11-2%dT20:36:20Z" % (9 - i), "sent_later": False})
                return 200, rows
            return signed_in(path, req, calls)

        def c_five(p, pr, calls):
            p.wait_for_timeout(300)
            for box in ("#sweeps", "#upkeep"):
                txt = p.inner_text(box)
                want(pr, box + " shows the newest five", txt, "1,005")
                if "1,006" in txt: pr.append(box + " shows a sixth row on the first page: " + txt)
                want(pr, box + " offers older rows", txt, "Older")

        ok &= run_case(pw, "Home: transfers and routine upkeep show only the 5 newest, with Older for the rest", five_handler, c_five)

        # On-chain transfers: pending with a mempool.space link, waiting with its reason.
        TXID = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab"
        def onchain_handler(path, req, calls):
            if path == "/api/v1/admin/settlements":
                if "group=upkeep" in (req.url or ""):
                    return 200, []
                import datetime as _d
                fresh = (_d.datetime.now(_d.timezone.utc) - _d.timedelta(minutes=20)).strftime("%Y-%m-%dT%H:%M:%SZ")
                return 200, [
                    {"kind": "sweep_onchain", "amount_sats": 50500, "status": "broadcast", "txid": TXID, "detail": "{}", "destination": "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4", "created_at": fresh},
                    {"kind": "sweep_onchain", "amount_sats": 30000, "status": "broadcast", "txid": TXID, "detail": "{}", "destination": "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx", "created_at": "2026-11-10T09:27:48Z"},
                    {"kind": "sweep_onchain", "amount_sats": 52000, "status": "waiting", "txid": None, "detail": "waiting for on-chain fees to drop to 5 sat/vB or less", "destination": "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4", "created_at": "2026-11-12T09:27:48Z"},
                    {"kind": "sweep_onchain", "amount_sats": 52000, "status": "sending", "txid": None, "detail": None, "destination": "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4", "created_at": "2026-11-13T09:27:48Z"},
                ]
            return signed_in(path, req, calls)

        def c_onchain(p, pr, calls):
            p.wait_for_timeout(300)
            txt = p.inner_text("#sweeps")
            want(pr, "pending text on the fresh on-chain transfer", txt, "Sent to the Bitcoin network")
            want(pr, "link text", txt, "View this transaction on mempool.space")
            want(pr, "the older one still names the transaction", txt, "On-chain transaction:")
            want(pr, "the waiting reason", txt, "Waiting: waiting for on-chain fees to drop to 5 sat/vB or less")
            want(pr, "the sending note", txt, "Handing this transfer to the wallet")
            hrefs = p.eval_on_selector_all("#sweeps a", "els => els.map(e => [e.href, e.target, e.rel])")
            if len(hrefs) != 2: pr.append("two links expected, saw " + str(hrefs)); return
            if hrefs[0][0] != "https://mempool.space/tx/" + TXID: pr.append("real-money transfers link to the main mempool.space: " + hrefs[0][0])
            if hrefs[1][0] != "https://mempool.space/signet/tx/" + TXID: pr.append("test-network transfers link to the signet pages: " + hrefs[1][0])
            if hrefs[0][1] != "_blank" or "noopener" not in hrefs[0][2]: pr.append("the link opens in a new tab safely: " + str(hrefs[0]))
        ok &= run_case(pw, "on-chain transfers: pending line with a mempool.space link, waiting reason", onchain_handler, c_onchain)

        # The automatic transfer waits for an Ark refresh: Home says so at the top of the transfers.
        import datetime as _d2
        def wait_handler_for(payout_set, waiting, at):
            def h(path, req, calls):
                if path == "/api/v1/admin/status":
                    w = {"offchain_sats": 78109, "in_transit_sats": 0}
                    if at: w["next_round_at"] = at
                    return 200, {"checks": [], "counters": {"renewals_waiting": waiting}, "wallet": w, "mode": "live", "usd_per_btc": 67000, "payout_set": payout_set}
                if path == "/api/v1/admin/settlements":
                    return 200, []
                return signed_in(path, req, calls)
            return h
        in10 = (_d2.datetime.now(_d2.timezone.utc) + _d2.timedelta(minutes=10, seconds=30)).strftime("%Y-%m-%dT%H:%M:%SZ")
        def c_wait(p, pr, calls):
            p.wait_for_timeout(400)
            txt = p.inner_text("#sweeps")
            want(pr, "pending line", txt, "Waiting for the Ark server to refresh your coins before sending")
            want(pr, "next round time", txt, "Next round in: 1")
            if "None yet" in txt: pr.append("the pending line replaces None yet")
        ok &= run_case(pw, "transfers: a renewal in progress shows the transfer is waiting for the refresh", wait_handler_for(True, 1, in10), c_wait)
        def c_nowait(p, pr, calls):
            p.wait_for_timeout(400)
            if "Waiting for the Ark server" in p.inner_text("#sweeps"): pr.append("nothing is waiting, so the line must not show")
        # A round the wallet started by itself: no renewal is recorded here and the wallet's own
        # "in a round" figure is 0, but its round list holds coins. Home still says so.
        def wallet_round_handler(path, req, calls):
            if path == "/api/v1/admin/status":
                w = {"offchain_sats": 39831, "in_transit_sats": 0, "in_round_sats": 37960, "in_round_coins": 20, "next_round_at": in10}
                return 200, {"checks": [], "counters": {"renewals_waiting": 0}, "wallet": w, "mode": "live", "usd_per_btc": 67000, "payout_set": True}
            if path == "/api/v1/admin/settlements":
                return 200, []
            return signed_in(path, req, calls)
        def c_wallet_round(p, pr, calls):
            p.wait_for_timeout(400)
            txt = p.inner_text("#sweeps")
            want(pr, "the coins held by the round", txt, "in 20 coins are being renewed by the Ark server")
            want(pr, "pending line", txt, "Waiting for the Ark server to refresh your coins before sending")
            want(pr, "next round time", txt, "Next round in: 1")
            bal = p.inner_text("#balance")
            want(pr, "balance note", bal, "being renewed by the Ark server. It is yours")
        ok &= run_case(pw, "transfers: a round the wallet started itself is shown too", wallet_round_handler, c_wallet_round)
        def received_handler_for(counters):
            def h(path, req, calls):
                if path == "/api/v1/admin/status":
                    w = {"offchain_sats": 39831, "in_transit_sats": 0}
                    return 200, {"checks": [], "counters": counters, "wallet": w, "mode": "live", "usd_per_btc": 67000, "payout_set": True}
                if path == "/api/v1/admin/settlements":
                    return 200, []
                return signed_in(path, req, calls)
            return h
        def c_received(p, pr, calls):
            p.wait_for_timeout(400)
            if not p.is_visible("#bal-received"): pr.append("the total received shows under the balance"); return
            t = p.inner_text("#bal-received")
            want(pr, "the server's total, with dollars", t, "Received so far: 1,234,567 sats ($")
            want(pr, "how many payments", t, "in 64 payments, orders and invoices together")
        def c_no_received(p, pr, calls):
            p.wait_for_timeout(400)
            if p.locator("#bal-received").count(): pr.append("no total line before the first payment, or from an older server")
        ok &= run_case(pw, "Home: the balance card says how much the server has received", received_handler_for({"renewals_waiting": 0, "received_sats_total": 1234567, "payments_counted": 64}), c_received)
        PNG_PATH = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "assets", "mascot", "lifter.png")
        PNG_BYTES = open(PNG_PATH, "rb").read()
        def brand_handler():
            st = {"accent": None, "logo": None, "bodies": []}
            def view(): return {"accent": st["accent"], "logo": st["logo"]}
            def h(path, req, calls):
                if path == "/brand/logo": return (200, PNG_BYTES) if st["logo"] else (404, {})
                if path == "/admin/brand/status": return 200, view()
                if path == "/admin/brand/logo":
                    body = req.post_data_buffer or b""
                    st["bodies"].append((req.headers.get("content-type"), body[:12], len(body)))
                    is_img = (
                        body.startswith(b"\x89PNG")
                        or body.startswith(b"\xff\xd8\xff")
                        or (len(body) >= 12 and body[:4] == b"RIFF" and body[8:12] == b"WEBP")
                    )
                    if not is_img: return 400, {"error": {"message": "Use a PNG, JPEG or WebP picture."}}
                    if len(body) > 500 * 1024: return 400, {"error": {"message": "That picture is too big. Use one under 500 KB."}}
                    st["logo"] = "/brand/logo?v=1a2b3c"; return 200, view()
                if path == "/admin/brand/logo/remove": st["logo"] = None; return 200, view()
                if path == "/admin/brand/accent":
                    st["accent"] = json.loads(req.post_data or "{}").get("accent"); return 200, view()
                return signed_in(path, req, calls)
            h.st = st
            return h
        bh = brand_handler()
        def c_brand_settings(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(600)
            p.evaluate("document.getElementById('fold-brand').open = true"); p.wait_for_timeout(200)
            if not p.is_visible("#brand-logo-file"): pr.append("Settings has a row for the checkout's look"); return
            bad = os.path.join(os.path.dirname(PNG_PATH), "..", "..", "README.md")
            p.set_input_files("#brand-logo-file", os.path.abspath(bad)); p.click("#brand-logo-save"); p.wait_for_timeout(400)
            if "PNG, JPEG or WebP" not in p.inner_text("#brand-card"): pr.append("a file that is not a picture is refused, in plain words")
            p.set_input_files("#brand-logo-file", PNG_PATH); p.click("#brand-logo-save"); p.wait_for_timeout(500)
            sent = bh.st["bodies"]
            if not sent or sent[-1][0] != "application/octet-stream" or not sent[-1][1].startswith(b"\x89PNG"):
                pr.append(f"the picture itself is sent, as plain bytes: {sent}")
            if not p.is_visible("#brand-logo-preview"): pr.append("the saved logo is shown as a preview")
            if "Saved. Your logo is on the payment page" not in p.inner_text("#brand-card"): pr.append("it says the logo was saved")
            if not p.locator("#dash-logo").count() or not p.evaluate("() => document.querySelector('header .dot').classList.contains('hidden')"):
                pr.append("saving a logo shows it in the payment server header")
            # A picture larger than 500 KB is shrunk in the browser before upload.
            big_png = p.evaluate("""() => {
                var c = document.createElement('canvas'); c.width = 900; c.height = 900;
                var ctx = c.getContext('2d');
                var img = ctx.createImageData(900, 900);
                var x = 1234567;
                for (var i = 0; i < img.data.length; i += 4) {
                    x = (x * 1664525 + 1013904223) >>> 0;
                    img.data[i] = x & 255; img.data[i+1] = (x >> 8) & 255;
                    img.data[i+2] = (x >> 16) & 255; img.data[i+3] = 255;
                }
                ctx.putImageData(img, 0, 0);
                return c.toDataURL('image/png').split(',')[1];
            }""")
            import base64
            big_bytes = base64.b64decode(big_png)
            if len(big_bytes) <= 500 * 1024:
                pr.append(f"test fixture should be over 500 KB, got {len(big_bytes)}")
            p.set_input_files("#brand-logo-file", {"name": "huge-logo.png", "mimeType": "image/png", "buffer": big_bytes})
            p.click("#brand-logo-save"); p.wait_for_timeout(1200)
            if len(bh.st["bodies"]) < 2 or bh.st["bodies"][-1][2] > 500 * 1024:
                pr.append(f"a >500 KB picture is shrunk to <= 500 KB before upload: {bh.st['bodies']}")
            if "Saved. Your logo is on the payment page" not in p.inner_text("#brand-card"):
                pr.append("a shrunk picture saves cleanly")
            if not p.is_visible("#brand-preview"): pr.append("Settings shows a live checkout preview card")
            p.evaluate("var c=document.getElementById('brand-accent'); c.value='#f9f9f9'; c.dispatchEvent(new Event('input'))")
            if not p.is_visible("#brand-contrast-note"): pr.append("a very light colour shows a low-contrast hint")
            p.evaluate("var c=document.getElementById('brand-accent'); c.value='#1a3f8f'; c.dispatchEvent(new Event('input'))")
            if p.is_visible("#brand-contrast-note"): pr.append("a readable colour hides the low-contrast hint")
            p.click("#brand-accent-save"); p.wait_for_timeout(400)
            if bh.st["accent"] != "#1a3f8f": pr.append(f"the colour is saved: {bh.st['accent']!r}")
            if p.evaluate("() => getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()") != "#1a3f8f":
                pr.append("saving a colour updates the admin buttons immediately")
            if p.evaluate("() => getComputedStyle(document.documentElement).getPropertyValue('--on-accent').trim()") != "#ffffff":
                pr.append("dark accent colour gets white button text")
            if not p.is_visible("#brand-accent-reset"): pr.append("a saved colour can go back to the standard orange")
            p.click("#brand-accent-reset"); p.wait_for_timeout(400)
            if p.evaluate("() => getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()") != "#ff8a00":
                pr.append("resetting the colour restores standard orange")
            p.click("#brand-logo-remove"); p.wait_for_timeout(400)
            if p.locator("#brand-logo-preview").count(): pr.append("Remove takes the logo away")
            if p.locator("#dash-logo").count() or p.evaluate("() => document.querySelector('header .dot').classList.contains('hidden')"):
                pr.append("removing the logo restores the header dot")
        ok &= run_case(pw, "settings: the checkout's look takes a logo picture and a colour, shrinks large ones, applies them to admin screens too, and refuses other files", bh, c_brand_settings)
        def brand_home_handler(brand_val):
            def h(path, req, calls):
                if path == "/brand/logo": return 200, PNG_BYTES
                if path == "/api/v1/admin/status":
                    return 200, {"checks": [], "counters": {"renewals_waiting": 0}, "wallet": {"offchain_sats": 0, "in_transit_sats": 0},
                                 "mode": "live", "usd_per_btc": 67000, "payout_set": True, "brand": brand_val}
                if path == "/api/v1/admin/settlements": return 200, []
                return signed_in(path, req, calls)
            return h
        def c_brand_home(p, pr, calls):
            p.wait_for_timeout(500)
            if not p.locator("#dash-logo").count(): pr.append("Home shows the saved logo in the header")
            if p.evaluate("() => getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()") != "#1a3f8f":
                pr.append("Home applies the saved button colour")
        ok &= run_case(pw, "Home: shows the shop's saved logo and button colour on load", brand_home_handler({"accent": "#1a3f8f", "logo": "/brand/logo?v=abc123"}), c_brand_home)
        def c_brand_home_bad(p, pr, calls):
            p.wait_for_timeout(500)
            if p.locator("#dash-logo").count(): pr.append("external logo URL is ignored on Home")
            if p.evaluate("() => getComputedStyle(document.documentElement).getPropertyValue('--accent').trim()") != "#ff8a00":
                pr.append("invalid colour string is ignored on Home")
        ok &= run_case(pw, "Home: ignores external logo URLs and invalid colour strings", brand_home_handler({"accent": "red;background:url(x)", "logo": "https://evil.example/logo.png"}), c_brand_home_bad)
        # Home in the owner's own currency (display only), chosen in Settings.
        CHOICES = ["USD", "EUR", "GBP", "CHF", "CAD", "AUD", "JPY"]
        PRICES = {"USD": 67000, "EUR": 61000, "GBP": 52000, "JPY": 10000000}
        def currency_handler(start_source="shop", start_code="EUR"):
            st = {"code": start_code, "source": start_source, "sent": []}
            def view():
                return {"code": st["code"], "source": st["source"], "per_btc": PRICES.get(st["code"]), "choices": CHOICES}
            def h(path, req, calls):
                if path == "/api/v1/admin/status":
                    w = {"offchain_sats": 100000, "in_transit_sats": 0}
                    return 200, {"checks": [], "counters": {"renewals_waiting": 0, "received_sats_total": 250000, "payments_counted": 3},
                                 "wallet": w, "mode": "live", "usd_per_btc": 67000, "payout_set": True, "display_currency": view()}
                if path == "/api/v1/admin/settlements":
                    return 200, []
                if path == "/admin/display-currency":
                    c = json.loads(req.post_data or "{}").get("currency"); st["sent"].append(c)
                    if c: st["code"], st["source"] = c.upper(), "chosen"
                    else: st["code"], st["source"] = start_code, start_source
                    return 200, view()
                return signed_in(path, req, calls)
            h.st = st
            return h
        ch = currency_handler()
        def c_currency(p, pr, calls):
            p.wait_for_timeout(500)
            bal = p.inner_text("#balance") if p.locator("#balance").count() else p.inner_text("body")
            want(pr, "the balance in the shop's currency", bal, "\u20ac61.00")
            if "$67.00" in bal: pr.append("no dollars once the shop's currency is known")
            want(pr, "received so far in euros", p.inner_text("#bal-received"), "250,000 sats (\u20ac152.50)")
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(500)
            want(pr, "the Settings row says what is shown", p.inner_text("#fold-currency summary"), "Showing Euro (EUR) next to sats")
            p.evaluate("document.getElementById('fold-currency').open = true"); p.wait_for_timeout(200)
            if not p.is_visible("#cur-select"): pr.append("a menu to choose the currency"); return
            opts = p.eval_on_selector_all("#cur-select option", "os => os.map(o => o.value)")
            if opts != [""] + CHOICES: pr.append(f"automatic plus the seven currencies: {opts}")
            want(pr, "automatic says why", p.inner_text("#cur-select option[value='']"), "the currency your shop's orders are priced in")
            want(pr, "honest that it is display only", p.inner_text("#cur-card"), "what customers pay, how your orders are priced and your bookkeeping files stay the same")
            p.select_option("#cur-select", "JPY"); p.wait_for_timeout(600)
            if ch.st["sent"][-1:] != ["JPY"]: pr.append(f"the choice is sent: {ch.st['sent']}")
            want(pr, "it says it saved", p.inner_text("#cur-card"), "Saved. Amounts now show in Japanese yen (JPY).")
            p.click('#tabs button[data-v="home"]'); p.wait_for_timeout(500)
            want(pr, "yen without decimals", p.inner_text("#bal-received"), "250,000 sats (\u00a525,000)")
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(300)
            p.evaluate("document.getElementById('fold-currency').open = true")
            p.select_option("#cur-select", ""); p.wait_for_timeout(600)
            if ch.st["sent"][-1:] != [None]: pr.append(f"automatic is sent as null: {ch.st['sent']}")
        ok &= run_case(pw, "Home in your own currency: the shop's currency by default, changed in Settings", ch, c_currency)
        def c_no_price(p, pr, calls):
            p.wait_for_timeout(500)
            t = p.inner_text("#bal-received")
            want(pr, "sats", t, "250,000 sats")
            if "$" in t or "CHF" in t: pr.append("no price for that currency: sats only, never dollars instead")
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(400)
            p.evaluate("document.getElementById('fold-currency').open = true"); p.wait_for_timeout(200)
            want(pr, "says why", p.inner_text("#cur-card"), "no recent bitcoin price for CHF")
        ok &= run_case(pw, "Home in your own currency: no price for it means sats only, and Settings says why", currency_handler("chosen", "CHF"), c_no_price)
        def old_server(path, req, calls):
            if path == "/api/v1/admin/status":
                w = {"offchain_sats": 100000, "in_transit_sats": 0}
                return 200, {"checks": [], "counters": {"renewals_waiting": 0, "received_sats_total": 250000, "payments_counted": 3}, "wallet": w, "mode": "live", "usd_per_btc": 67000, "payout_set": True}
            if path == "/api/v1/admin/settlements":
                return 200, []
            return signed_in(path, req, calls)
        def c_old_server(p, pr, calls):
            p.wait_for_timeout(500)
            want(pr, "dollars, as before", p.inner_text("#bal-received"), "250,000 sats ($167.50)")
        ok &= run_case(pw, "Home in your own currency: an older server's answer still shows dollars", old_server, c_old_server)
        def c_milestone(p, pr, calls):
            p.wait_for_timeout(500)
            if p.is_visible("#milestone"): pr.append("the first look celebrates nothing from the past")
            if p.evaluate("localStorage.getItem('ebp-milestone-seen')") != "1000000": pr.append("the first look remembers the milestone reached")
            # As if this browser last saw the first-payment milestone, before the shop crossed a million.
            p.evaluate("localStorage.setItem('ebp-milestone-seen', '1')")
            p.reload(); p.wait_for_timeout(700)
            if not p.is_visible("#milestone"): pr.append("a new milestone is celebrated on Home"); return
            want(pr, "the milestone, in words", p.inner_text("#milestone"), "1,000,000 sats received!")
            if p.locator(".confetti i").count() < 20: pr.append("confetti falls")
            p.click("#milestone-close"); p.wait_for_timeout(200)
            if p.is_visible("#milestone"): pr.append("Nice! puts it away")
            p.reload(); p.wait_for_timeout(700)
            if p.is_visible("#milestone"): pr.append("each milestone is celebrated once")
        ok &= run_case(pw, "Home: a new milestone of money received is celebrated once, never the past", received_handler_for({"renewals_waiting": 0, "received_sats_total": 1234567, "payments_counted": 64, "milestone_sats": 1000000}), c_milestone)
        def backup_handler(path, req, calls):
            if path == "/api/v1/admin/status":
                line = {"id": "backup", "level": "warn", "title": "Your last backup is 23 days old",
                        "detail": "Payments, invoices and settings since then are not in it. Download a fresh one.",
                        "steps": ["Tap this line, or open Settings, Download a backup.", "Type your admin password and tap Download encrypted backup.", "Keep the file somewhere that is not this server: your phone's files, your computer or cloud storage."]}
                return 200, {"checks": [line], "counters": {}, "wallet": {}, "mode": "live", "usd_per_btc": 67000}
            return signed_in(path, req, calls)
        def c_backup(p, pr, calls):
            p.wait_for_timeout(500)
            line = p.locator(".check", has_text="Your last backup is 23 days old")
            if not line.count(): pr.append("Home shows how old the last backup is"); return
            t = line.first.inner_text()
            want(pr, "what to do, in steps", t, "Download encrypted backup")
            want(pr, "the summary counts it", p.inner_text(".hsum"), "1 thing needs a look")
            line.first.click(); p.wait_for_timeout(400)
            if not p.is_visible("#v-set"): pr.append("tapping the line goes to Settings")
            if not p.evaluate("document.getElementById('fold-backup').open"): pr.append("with Download a backup open")
        ok &= run_case(pw, "Home: an old backup is a yellow line that opens Download a backup", backup_handler, c_backup)
        ok &= run_case(pw, "Home: no received line before the first payment", received_handler_for({"renewals_waiting": 0, "received_sats_total": 0, "payments_counted": 0}), c_no_received)
        ok &= run_case(pw, "Home: no received line from an older server that does not send it", received_handler_for({"renewals_waiting": 0}), c_no_received)
        ok &= run_case(pw, "transfers: no waiting line without a renewal", wait_handler_for(True, 0, None), c_nowait)
        ok &= run_case(pw, "transfers: no waiting line without a payout address", wait_handler_for(False, 1, None), c_nowait)

        # A renewal that waits for an Ark round says when the next round starts.
        import datetime, re as _re
        def round_handler_for(at):
            def h(path, req, calls):
                if path == "/api/v1/admin/status":
                    w = {"next_round_at": at} if at else {}
                    return 200, {"checks": [], "counters": {"renewals_waiting": 1}, "wallet": w, "mode": "live", "usd_per_btc": 67000}
                if path == "/api/v1/admin/settlements":
                    if "group=upkeep" in (req.url or ""):
                        return 200, [
                            {"kind": "renew", "amount_sats": 995, "status": "requested", "detail": "asked to renew 1 coins in the Ark server's next round", "destination": None, "created_at": "2026-11-21T09:27:48Z"},
                            {"kind": "renew", "amount_sats": 754, "status": "renewed", "detail": None, "destination": None, "created_at": "2026-11-15T20:06:47Z"},
                        ]
                    return 200, []
                return signed_in(path, req, calls)
            return h
        soon = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=37, seconds=30)).strftime("%Y-%m-%dT%H:%M:%SZ")
        def c_round_soon(p, pr, calls):
            p.wait_for_timeout(400)
            txt = p.inner_text("#upkeep")
            if not _re.search(r"Next round in: (37|38) minutes", txt): pr.append("the waiting renewal should say how many minutes to the next round, saw: " + txt)
            if txt.count("Next round") != 1: pr.append("only the waiting renewal should show it, saw: " + txt)
        ok &= run_case(pw, "a renewal waiting for a round says how long until the next round", round_handler_for(soon), c_round_soon)

        late = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(minutes=2)).strftime("%Y-%m-%dT%H:%M:%SZ")
        def c_round_late(p, pr, calls):
            p.wait_for_timeout(400)
            want(pr, "a round time in the past", p.inner_text("#upkeep"), "starting any moment now")
        ok &= run_case(pw, "a round time that has just passed says any moment now", round_handler_for(late), c_round_late)

        def c_round_unknown(p, pr, calls):
            p.wait_for_timeout(400)
            if "Next round" in p.inner_text("#upkeep"): pr.append("no round time known, so nothing should be claimed")
        ok &= run_case(pw, "no round time known: the line is left out", round_handler_for(None), c_round_unknown)
        def off_handler(path, req, calls):
            if path == "/admin/session":
                return 200, {"authenticated": True, "csrf": "tok", "password_set": True, "twofa": True, "paused": False}
            if path == "/admin/2fa/status":
                return 200, {"recovery_left": 10}
            return signed_in(path, req, calls)

        def c_one_off(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(300)
            p.evaluate("var d = document.getElementById('twofa-card').closest('details'); if (d) d.open = true;"); p.wait_for_timeout(200)
            card = p.locator("#twofa-card")
            if card.get_by_role("button", name="Turn off app code", exact=True).count() != 1: pr.append("before opening: expected one Turn off app code button")
            card.get_by_role("button", name="Turn off app code", exact=True).click(); p.wait_for_timeout(200)
            names = [b.inner_text() for b in card.locator("button:visible").all()]
            offs = [n for n in names if n.lower().startswith("turn off")]
            if offs != ["Turn off app code"]: pr.append(f"after opening: expected exactly one turn-off button, saw {names}")
            card.get_by_role("button", name="Cancel").click(); p.wait_for_timeout(200)
            if card.get_by_role("button", name="Turn off app code", exact=True).count() != 1 or not card.get_by_role("button", name="Turn off app code", exact=True).is_visible(): pr.append("Cancel should bring the first button back")
            if card.locator("#tf-off-pw").count(): pr.append("Cancel should close the form")

        ok &= run_case(pw, "turning off two-step sign-in shows one Turn off button at a time", off_handler, c_one_off)

        # Home reminder to turn on two-step sign-in: stays on a real-money server after "password only".
        def nudge_handler(mode, twofa, declined):
            def h(path, req, calls):
                if path == "/admin/session":
                    return 200, {"authenticated": True, "csrf": "tok", "password_set": True, "twofa": twofa, "twofa_declined": declined, "paused": False}
                if path == "/api/v1/admin/status":
                    return 200, {"checks": [], "counters": {}, "wallet": {}, "mode": mode, "usd_per_btc": 67000}
                if path == "/admin/2fa/status":
                    return 200, {"recovery_left": 10}
                return None
            return h

        def c_nudge_live(p, pr, calls):
            if not p.is_visible("#twofa-prompt"): pr.append("the reminder should show on Home"); return
            t = p.inner_text("#twofa-prompt")
            want(pr, "title", t, "Only your password protects this server")
            want(pr, "says real money", t, "real money")
            want(pr, "mentions the 24-hour wait", t, "24 hours")
            if "skip" in t.lower(): pr.append("the reminder has no Skip button: they already chose once")
            names = [b.inner_text() for b in p.locator("#twofa-prompt button").all()]
            if names != ["Turn on two-step sign-in"]: pr.append(f"expected one button, saw {names}")
            p.get_by_role("button", name="Turn on two-step sign-in").click(); p.wait_for_timeout(300)
            if not p.is_visible("#twofa-card"): pr.append("the button should open the two-step form in Settings")
            if count(calls, "POST", "/admin/2fa/skip"): pr.append("nothing may be skipped or changed by this button")

        def c_nudge_hidden(p, pr, calls):
            if p.is_visible("#twofa-prompt"): pr.append("no reminder here: " + p.inner_text("#twofa-prompt")[:80])

        def c_nudge_first(p, pr, calls):
            if not p.is_visible("#twofa-prompt"): pr.append("the first-time offer should show"); return
            want(pr, "first-time offer", p.inner_text("#twofa-prompt"), "Add a second lock")
            if not p.get_by_role("button", name="Skip, use password only").count(): pr.append("the first-time offer keeps its Skip button")

        ok &= run_case(pw, "Home: real-money server that skipped two-step sign-in keeps a calm reminder with one button", nudge_handler("live", False, True), c_nudge_live)
        ok &= run_case(pw, "Home: a test server that skipped two-step sign-in is left alone", nudge_handler("test", False, True), c_nudge_hidden)
        ok &= run_case(pw, "Home: two-step sign-in on, no reminder even on real money", nudge_handler("live", True, False), c_nudge_hidden)
        ok &= run_case(pw, "Home: real-money first visit still shows the first-time offer with Skip", nudge_handler("live", False, False), c_nudge_first)

        ok &= run_case(pw, "destructive buttons ask in the page first, and nothing happens until confirmed", hooks_handler, c_confirms)

        # ---- passkeys (beta) in the two-step card
        KEY = {"id": 1, "name": "Bitwarden on my laptop", "synced": True, "created_at": 1700000000, "last_used_at": None}
        OPTIONS = {"challenge": "AAAA", "rp": {"id": "pay.example.com", "name": "Easy Bitcoin Payments"},
                   "user": {"id": "AAAA", "name": "Shop", "displayName": "Shop"}, "pubKeyCredParams": [{"type": "public-key", "alg": -7}],
                   "timeout": 120000, "attestation": "none", "authenticatorSelection": {"userVerification": "preferred"}, "excludeCredentials": []}

        GET_OPTIONS = {"challenge": "AAAA", "rpId": "pay.example.com", "timeout": 120000, "userVerification": "preferred",
                       "allowCredentials": [{"type": "public-key", "id": "AAAA"}]}

        def passkey_handler(keys, unavailable=None, twofa=True):
            cur = list(keys)

            def h(path, req, calls):
                if path == "/admin/session":
                    return 200, {"authenticated": True, "csrf": "tok", "password_set": True, "twofa": twofa, "paused": False, "passkeys": bool(cur)}
                if path == "/admin/2fa/status":
                    return 200, {"enabled": twofa, "recovery_left": 9, "passkeys": len(cur)}
                if path == "/admin/passkeys/status":
                    return 200, {"two_step_on": twofa, "passkeys": cur, "max": 10, "unavailable": unavailable}
                if path == "/admin/passkeys/begin":
                    return 200, {"options": OPTIONS}
                if path == "/admin/passkeys/stepup/begin":
                    return 200, {"options": GET_OPTIONS}
                if path == "/admin/passkeys/stepup/finish":
                    return 200, {"ticket": "TICKET123"}
                if path == "/admin/passkeys/disable":
                    cur.clear()
                    return 200, {"passkeys": []}
                return signed_in(path, req, calls)
            return h

        def open_settings(p):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(300)
            p.evaluate("var d = document.getElementById('twofa-card').closest('details'); if (d) d.open = true;"); p.wait_for_timeout(300)

        def c_pk_list(p, pr, calls):
            open_settings(p)
            card = p.locator("#twofa-card"); txt = card.inner_text()
            for w in ("Authenticator app code", "Passkeys (beta)", "Bitwarden on my laptop", "kept in a password manager", "not used yet",
                      "What is the difference?", "To turn the app code off, first turn off your passkeys"):
                want(pr, "card shows", txt, w)
            for b in ("Turn off app code", "Add a passkey", "Turn off passkeys", "Remove"):
                if card.get_by_role("button", name=b, exact=True).count() != 1: pr.append(f"expected one '{b}' button")
            # Remove has room: one line, under the passkey's text, not squeezed beside it.
            rm = card.get_by_role("button", name="Remove", exact=True).bounding_box()
            line = p.locator(".pkrow > span").first.bounding_box()
            if rm["height"] > 50: pr.append(f"the Remove button text wraps (height {rm['height']:.0f}px)")
            if rm["y"] < line["y"] + line["height"] - 1: pr.append("the Remove button should sit under the passkey's text")
            if rm["width"] < 60: pr.append(f"the Remove button is cramped (width {rm['width']:.0f}px)")
            card.get_by_role("button", name="Turn off passkeys", exact=True).click(); p.wait_for_timeout(200)
            if not p.is_visible("#pk-pw") or not p.is_visible("#pk-code"): pr.append("turning passkeys off asks for the password and a code")
            want(pr, "explains what stays", p.inner_text("#pk-box"), "Your app code stays on")
            card.get_by_role("button", name="Cancel", exact=True).last.click(); p.wait_for_timeout(200)
            card.get_by_role("button", name="Remove", exact=True).click(); p.wait_for_timeout(200)
            want(pr, "remove names the passkey", p.inner_text("#pk-box"), "Remove Bitwarden on my laptop?")
            if p.is_visible("#pk-name"): pr.append("removing does not ask for a name")
            card.get_by_role("button", name="Cancel", exact=True).last.click(); p.wait_for_timeout(200)
            want(pr, "list comes back", p.inner_text("#pk-box"), "Bitwarden on my laptop")

        ok &= run_case(pw, "passkeys: the list, both turn-off choices and the remove form", passkey_handler([KEY]), c_pk_list)

        def c_pk_add(p, pr, calls):
            open_settings(p)
            card = p.locator("#twofa-card")
            card.get_by_role("button", name="Add a passkey", exact=True).click(); p.wait_for_timeout(200)
            for i in ("#pk-pw", "#pk-code", "#pk-name"):
                if not p.is_visible(i): pr.append(f"the add form needs {i}")
            p.fill("#pk-pw", "a good long password"); p.fill("#pk-code", "123456"); p.fill("#pk-name", "My phone")
            card.get_by_role("button", name="Add passkey", exact=True).click(); p.wait_for_timeout(500)
            if count(calls, "POST", "/admin/passkeys/begin") != 1: pr.append("adding should ask the server to begin once")
            if count(calls, "POST", "/admin/passkeys/finish"): pr.append("a cancelled prompt must not save anything")
            want(pr, "cancelled prompt message", p.inner_text("#pk-msg"), "cancelled or timed out")
            if not card.get_by_role("button", name="Add passkey", exact=True).is_enabled(): pr.append("the button should work again after a cancelled prompt")

        ok &= run_case(pw, "passkeys: a cancelled browser prompt says so and saves nothing", passkey_handler([]), c_pk_add)

        def c_pk_none(p, pr, calls):
            open_settings(p)
            card = p.locator("#twofa-card"); txt = card.inner_text()
            want(pr, "empty state", txt, "None yet")
            if card.get_by_role("button", name="Turn off passkeys", exact=True).count(): pr.append("nothing to turn off yet")
            if card.get_by_role("button", name="Add a passkey", exact=True).count() != 1: pr.append("one Add a passkey button")
            if p.is_visible("#twofa-card .hidden"): pr.append("hidden note should stay hidden with no passkeys")

        ok &= run_case(pw, "passkeys: none yet offers only Add", passkey_handler([]), c_pk_none)

        def c_pk_unavailable(p, pr, calls):
            open_settings(p)
            txt = p.locator("#twofa-card").inner_text()
            want(pr, "reason", txt, "cannot be used on this server's address")
            want(pr, "reason detail", txt, "web address with a name")
            if p.locator("#twofa-card").get_by_role("button", name="Add a passkey").count(): pr.append("no Add button when passkeys cannot work here")

        ok &= run_case(pw, "passkeys: a server address that cannot hold them says why", passkey_handler([], unavailable="Passkeys need this server to have a web address with a name"), c_pk_unavailable)

        def c_pk_off_state(p, pr, calls):
            open_settings(p)
            txt = p.locator("#twofa-card").inner_text()
            want(pr, "tells when passkeys come", txt, "once the app code is on")
            if p.locator("#pk-box").count(): pr.append("no passkey section while the app code is off")

        ok &= run_case(pw, "passkeys: not offered until the app code is on", passkey_handler([], twofa=False), c_pk_off_state)

        def c_pk_stepup(p, pr, calls):
            open_settings(p)
            card = p.locator("#twofa-card")
            card.get_by_role("button", name="Turn off passkeys", exact=True).click(); p.wait_for_timeout(200)
            if card.get_by_role("button", name="Use a passkey instead").count() != 1: pr.append("the code box should offer a passkey")
            card.get_by_role("button", name="Use a passkey instead").click(); p.wait_for_timeout(500)
            if count(calls, "POST", "/admin/passkeys/stepup/begin") != 1 or count(calls, "POST", "/admin/passkeys/stepup/finish") != 1:
                pr.append("approving should ask the server to begin and finish once")
            fin = [c for c in calls if c[1] == "/admin/passkeys/stepup/finish"]
            if fin:
                for k in ("challenge", "client_data_json", "authenticator_data", "signature", '"id":"AAAA"'):
                    if k not in (fin[0][2] or ""): pr.append(f"finish body lacks {k}")
            want(pr, "approved note", card.inner_text(), "Passkey approved")
            if p.get_attribute("#pk-code", "type") != "password": pr.append("the ticket should be hidden as dots")
            p.fill("#pk-pw", "a good long password")
            card.get_by_role("button", name="Turn off passkeys", exact=True).last.click(); p.wait_for_timeout(400)
            sent = [c for c in calls if c[1] == "/admin/passkeys/disable"]
            if len(sent) != 1 or '"code":"pk:TICKET123"' not in (sent[0][2] or ""): pr.append(f"the action should carry the ticket as its code, saw {sent}")
            if p.locator("#pk-code").count(): pr.append("the form should be gone after turning passkeys off")
            if p.locator(".pkuse").count(): pr.append("no passkeys left, so no passkey buttons")

        ok &= run_case(pw, "passkeys: a code box offers a passkey and sends its ticket in place of a code", passkey_handler([KEY]), c_pk_stepup)

        def c_pk_typing(p, pr, calls):
            open_settings(p)
            card = p.locator("#twofa-card")
            card.get_by_role("button", name="Turn off passkeys", exact=True).click(); p.wait_for_timeout(200)
            card.get_by_role("button", name="Use a passkey instead").click(); p.wait_for_timeout(400)
            # A visible way back to an app code: always a hint, and a button once a passkey approved.
            want(pr, "hint", card.inner_text(), "Passkey not working? Type the 6-digit code from your authenticator app")
            if not card.get_by_role("button", name="Use an app code instead").is_visible(): pr.append("after approving, a 'Use an app code instead' button must show")
            card.get_by_role("button", name="Use an app code instead").click(); p.wait_for_timeout(100)
            if p.input_value("#pk-code") != "": pr.append("'Use an app code instead' must empty the box")
            if p.get_attribute("#pk-code", "type") == "password": pr.append("'Use an app code instead' gives a normal code box back")
            if p.is_visible("#twofa-card .pknote"): pr.append("the approved note goes with the approval")
            if card.get_by_role("button", name="Use an app code instead").is_visible(): pr.append("the switch button hides once it has been used")
            card.get_by_role("button", name="Use a passkey instead").click(); p.wait_for_timeout(400)
            p.click("#pk-code"); p.keyboard.type("1"); p.wait_for_timeout(100)
            if card.get_by_role("button", name="Use an app code instead").is_visible(): pr.append("typing a code hides the switch button too")
            if p.get_attribute("#pk-code", "type") == "password": pr.append("typing over an approval should show the box as a normal code box again")
            if p.is_visible("#twofa-card .pknote"): pr.append("the approved note should go when the user types a code instead")
            p.evaluate("window.__pkCancel = true")
            p.fill("#pk-code", "")
            card.get_by_role("button", name="Use a passkey instead").click(); p.wait_for_timeout(400)
            want(pr, "cancel message", card.inner_text(), "cancelled or timed out")
            if p.input_value("#pk-code") != "": pr.append("a cancelled passkey must leave the box empty")

        ok &= run_case(pw, "passkeys: typing a code replaces an approval, and a cancelled prompt leaves the box empty", passkey_handler([KEY]), c_pk_typing)

        def login_pk_handler(offer):
            def h(path, req, calls):
                if path == "/admin/session":
                    return 200, {"authenticated": False, "password_set": True}
                if path == "/admin/login":
                    return 200, {"code_required": True, "passkey": GET_OPTIONS if offer else None}
                if path == "/admin/login/passkey":
                    return 200, {"authenticated": True, "csrf": "tok"}
                return signed_in(path, req, calls)
            return h

        def c_login_pk(p, pr, calls):
            p.fill("#pw", "a good long password"); p.click("#login-btn"); p.wait_for_timeout(400)
            if not p.is_visible("#code-box"): pr.append("the code box should show")
            if not p.is_visible("#login-pk-btn"): pr.append("a passkey button should show under the code box")
            p.click("#login-pk-btn"); p.wait_for_timeout(600)
            sent = [c for c in calls if c[1] == "/admin/login/passkey"]
            if len(sent) != 1 or "client_data_json" not in (sent[0][2] or ""): pr.append(f"the passkey answer should be sent once, saw {sent}")
            if p.is_visible("#v-login"): pr.append("should be signed in")
            if p.is_visible("#login-pk-btn"): pr.append("the passkey button should be gone once signed in")

        ok &= run_case(pw, "sign-in: a passkey can stand in for the code", login_pk_handler(True), c_login_pk)

        def c_login_no_pk(p, pr, calls):
            p.fill("#pw", "a good long password"); p.click("#login-btn"); p.wait_for_timeout(400)
            if not p.is_visible("#code-box"): pr.append("the code box should show")
            if p.is_visible("#login-pk-btn"): pr.append("no passkeys, so no passkey button")

        ok &= run_case(pw, "sign-in: no passkey button when there are no passkeys", login_pk_handler(False), c_login_no_pk)

        def c_login_pk_cancel(p, pr, calls):
            p.evaluate("window.__pkCancel = true")
            p.fill("#pw", "a good long password"); p.click("#login-btn"); p.wait_for_timeout(400)
            p.click("#login-pk-btn"); p.wait_for_timeout(500)
            want(pr, "cancel text", p.inner_text("#login-err"), "cancelled or timed out")
            if count(calls, "POST", "/admin/login/passkey"): pr.append("nothing is sent when the prompt is cancelled")
            if not p.is_visible("#code-box"): pr.append("the code box should stay so a code can be typed")
            if not p.is_enabled("#login-pk-btn"): pr.append("the passkey button should work again")

        ok &= run_case(pw, "sign-in: a cancelled passkey prompt says so and lets the user type a code", login_pk_handler(True), c_login_pk_cancel)

        def pw_handler(path, req, calls):
            if path == "/admin/password":
                return 200, {}
            if path == "/admin/logout":
                return 200, {}
            return signed_in(path, req, calls)

        def c_pw(p, pr, calls):
            p.click('#tabs button[data-v="set"]')
            p.evaluate("document.querySelectorAll('#v-set details.fold').forEach(function(d){d.open=true})")
            p.fill("#pw-cur", "old"); p.fill("#pw-new", "new password that is long enough")
            p.click("#pw-save"); p.wait_for_timeout(300)
            if not p.is_visible("#v-login"): pr.append("should go back to sign-in")
            want(pr, "says it worked", p.inner_text("#login-note"), "Password changed. Sign in with your new password.")

        def c_logout(p, pr, calls):
            p.click("#logout"); p.wait_for_timeout(300)
            if p.is_visible("#login-note"): pr.append("signing out must not claim the password changed")

        ok &= run_case(pw, "password changed: the sign-in screen says so", pw_handler, c_pw)
        ok &= run_case(pw, "plain sign-out shows no password message", pw_handler, c_logout)

        def login_handler(path, req, calls):
            if path == "/admin/session":
                return 200, {"authenticated": False, "password_set": True}
            return None

        def c_forgot(p, pr, calls):
            t = p.inner_text("#v-login")
            want(pr, "forgot heading", t, "Forgot your password?")
            want(pr, "names the place", t, "payment server's Console")
            href = p.get_attribute("#forgot-link", "href") or ""
            if "IF_SOMETHING_LOOKS_WRONG.md#2-" not in href: pr.append(f"link should reach the reset guide section, saw {href}")
            if p.get_attribute("#forgot-link", "target") != "_blank" or "noopener" not in (p.get_attribute("#forgot-link", "rel") or ""): pr.append("link should open safely in a new tab")
            p.fill("#pw", "wrong"); p.click("#login-btn"); p.wait_for_timeout(300)
            if p.get_attribute("#login-err", "role") != "alert": pr.append("login error should be announced")

        ok &= run_case(pw, "sign-in screen: Forgot your password? with a real link, errors announced", login_handler, c_forgot)

        # cards that cannot load say so and retry
        state = {"n": 0}

        def retry_handler(path, req, calls):
            if path in ("/api/v1/admin/version", "/admin/reconcile/status", "/admin/alerts/status"):
                if calls.count(calls[-1]) == 1 and not state.get(path):
                    state[path] = True
                    return 500, {"error": {"message": "nope"}}
                if path == "/api/v1/admin/version":
                    return 200, {"current": "0.2.0-rc2", "update_available": False}
                if path == "/admin/reconcile/status":
                    return 200, {"paid_orders": 1, "swept_sats": 500, "due": True, "days": 7, "paid_sats": 600, "last_checked_at": None}
                return 200, {"state": "undecided"}
            return signed_in(path, req, calls)

        def c_retry(p, pr, calls):
            for sel, text in (("#update", "We couldn't check for updates."), ("#recon", "We couldn't check your backup."), ("#phone-home", "We couldn't check your alert settings.")):
                want(pr, sel + " message", p.inner_text(sel), text)
                if not p.is_visible(sel + " button"): pr.append(sel + " needs a Try again button")
            p.click("#update button"); p.click("#recon button"); p.click("#phone-home button"); p.wait_for_timeout(400)
            if "couldn't" in p.inner_text("#update").lower(): pr.append("updates card should recover after Try again")
            want(pr, "backup card recovers", p.inner_text("#recon"), "weekly wallet check")

        ok &= run_case(pw, "cards that fail to load say so and offer Try again", retry_handler, c_retry)

        def err_handler(path, req, calls):
            if path == "/api/v1/stores/webhook":
                return 500, {}
            return signed_in(path, req, calls)

        def c_docs(p, pr, calls):
            p.click('#tabs button[data-v="hooks"]')
            p.fill("#hook-url", "https://shop.example/x"); p.click("#hook-save"); p.wait_for_timeout(300)
            a = p.locator("#hook-msg a")
            if a.count() != 1: pr.append("the server-problem message should contain a link to Known issues")
            else:
                if "KNOWN_ISSUES.md" not in (a.get_attribute("href") or ""): pr.append("wrong link target")
            if p.get_attribute("#hook-msg", "role") != "alert": pr.append("problem messages should be announced")

        ok &= run_case(pw, "server-problem message links to Known issues and is announced", err_handler, c_docs)

        # ---- Emergency withdrawal: fee money and why Start is grey ----
        TB = "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"
        ARK = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"

        def exit_handler(mode="test", confirmed=0, pending=0, needed=894):
            def h(path, req, calls):
                if path == "/api/v1/admin/status":
                    return 200, {"checks": [], "counters": {}, "wallet": {}, "mode": mode, "usd_per_btc": 67000}
                if path == "/admin/exit/status":
                    return 200, {"min_exit_sats": 50000, "ark_sats": 500000, "fee": {"broadcast_sat": 894, "claim_sat": 28, "total_sat": 922, "txs_to_broadcast": 3},
                                 "onchain_confirmed_sats": confirmed, "onchain_pending_sats": pending, "deposit_needed_sats": needed, "deadline": 1900000000,
                                 "asp_connected": True, "two_step_on": True, "allowed": True, "refusal": None, "in_progress_since": None, "live": [],
                                 "claimable": False, "destination": None, "opted_in": True, "reserve_floor_sats": 5000}
                if path == "/admin/exit/deposit-address":
                    return 200, {"address": TB}
                return signed_in(path, req, calls)
            return h

        def open_exit(p):
            p.click('#tabs button[data-v="set"]')
            p.evaluate("document.querySelectorAll('#v-set details.fold').forEach(function(d){d.open=true})")
            p.evaluate("document.getElementById('ex-box').open = true")
            p.wait_for_timeout(700)

        def c_short(p, pr, calls):
            open_exit(p)
            want(pr, "needs line", p.inner_text("#ex-fee-rows"), "Fee money the server needs")
            want(pr, "needed amount", p.inner_text("#ex-fee-rows"), "894")
            want(pr, "what is there now", p.inner_text("#ex-fee-rows"), "On the server now (confirmed)")
            want(pr, "still to send", p.inner_text("#ex-fee-rows"), "Still to send")
            want(pr, "verdict says not enough", p.inner_text("#ex-fee-verdict"), "Not enough yet: send at least")
            want(pr, "address shows without a click", p.inner_text("#ex-addr"), TB)
            if not p.is_visible("#ex-qr img"): pr.append("the QR code for the deposit address should show")
            want(pr, "says it is not an Ark address", p.inner_text("#ex-addr-box"), "not an Ark address")
            if count(calls, "POST", "/admin/exit/deposit-address") != 1: pr.append("the address should be fetched once, not on every refresh")
            want(pr, "grey explained up front", p.inner_text("#ex-checks"), "grey until these are done (5 to go)")
            want(pr, "fee money is the first reason", p.inner_text("#ex-checks"), "send at least 894 sats")
            p.fill("#ex-dest", ARK)
            want(pr, "Ark address caught as you type", p.inner_text("#ex-dest-note"), "That is an Ark address")
            want(pr, "and listed as a reason", p.inner_text("#ex-checks"), "That is an Ark address")
            p.fill("#ex-dest", "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4")
            want(pr, "real address on play money", p.inner_text("#ex-dest-note"), "real-Bitcoin address, but this server uses play money")
            p.fill("#ex-dest", "not an address")
            want(pr, "nonsense caught", p.inner_text("#ex-dest-note"), "does not look like a Bitcoin address")
            p.fill("#ex-dest", TB)
            want(pr, "good address accepted", p.inner_text("#ex-dest-note"), "Looks like a regular Bitcoin address")
            p.fill("#ex-pw", "correct horse battery staple"); p.fill("#ex-code", "123456"); p.check("#ex-ok")
            if not p.is_disabled("#ex-start"): pr.append("Start must stay grey while the fee money is missing")
            want(pr, "one reason left, and it is the fee money", p.inner_text("#ex-checks"), "(1 to go)")
            want(pr, "reason names the amount", p.inner_text("#ex-checks"), "\u2717 Fee money: send at least 894 sats")

        ok &= run_case(pw, "emergency withdrawal: fee money amounts, deposit address, and why Start is grey", exit_handler(), c_short)

        # Slow wallet answer: the section says it is checking, then shows its rows.
        def slow_exit_handler(path, req, calls):
            if path == "/admin/exit/status":
                import time; time.sleep(1.5)
            return exit_handler()(path, req, calls)
        def c_slow_exit(p, pr, calls):
            p.click('#tabs button[data-v="set"]')
            p.evaluate("document.getElementById('ex-box').open = true")
            p.wait_for_timeout(100)
            # Settings fetched the status ahead of time (exactly one call so far, plus none on open).
            n = len([c for c in calls if c[1] == "/admin/exit/status"])
            if n < 1: pr.append("the emergency status should be asked as soon as Settings opens")
            p.wait_for_timeout(3000)
            if not p.is_hidden("#ex-loading"): pr.append("the checking line should go away once the answer arrives")
            if p.is_hidden("#ex-left-box") and p.is_hidden("#ex-start-fold"): pr.append("the rows should be listed after the answer")
        ok &= run_case(pw, "emergency section: a slow wallet answer is prefetched and shows a checking line", slow_exit_handler, c_slow_exit)

        def c_enough(p, pr, calls):
            open_exit(p)
            want(pr, "verdict says enough", p.inner_text("#ex-fee-verdict"), "Enough")
            if p.is_visible("#ex-addr-box"): pr.append("no deposit address is needed once the fee money is there")
            p.fill("#ex-dest", TB); p.fill("#ex-pw", "correct horse battery staple"); p.fill("#ex-code", "123456")
            if not p.is_disabled("#ex-start"): pr.append("Start must wait for the tick-box")
            want(pr, "tick-box is the one reason", p.inner_text("#ex-checks"), "Tick the box above the button")
            p.check("#ex-ok")
            if p.is_disabled("#ex-start"): pr.append("Start should be enabled when everything is done")
            want(pr, "ready message", p.inner_text("#ex-checks"), "Everything is ready")

        ok &= run_case(pw, "emergency withdrawal: enough fee money, Start turns on only when everything is done", exit_handler(confirmed=1200, needed=0), c_enough)

        def c_wait(p, pr, calls):
            open_exit(p)
            want(pr, "waiting row", p.inner_text("#ex-fee-rows"), "Sent, waiting for 1 confirmation")
            want(pr, "verdict says waiting, not missing", p.inner_text("#ex-fee-verdict"), "waiting for 1 confirmation")
            want(pr, "checklist says waiting", p.inner_text("#ex-checks"), "waiting for 1 confirmation")

        def fundable_handler():
            base = exit_handler(confirmed=1500, needed=0)
            def h(path, req, calls):
                if path == "/admin/exit/status":
                    code, body = base(path, req, calls)
                    body["fundable"] = False
                    return code, body
                return base(path, req, calls)
            return h

        def c_unfundable(p, pr, calls):
            open_exit(p)
            p.fill("#ex-dest", TB); p.fill("#ex-pw", "pw"); p.fill("#ex-code", "123456"); p.check("#ex-ok")
            want(pr, "says the wallet does not count it", p.inner_text("#ex-fee-verdict"), "Not usable yet")
            want(pr, "checklist says so", p.inner_text("#ex-checks"), "does not count it as usable")
            if not p.is_disabled("#ex-start"): pr.append("Start must stay grey while the wallet says it cannot fund the withdrawal")

        ok &= run_case(pw, "emergency withdrawal: the wallet's own cannot-fund warning keeps Start grey", fundable_handler(), c_unfundable)

        ok &= run_case(pw, "emergency withdrawal: money sent but not confirmed yet says so", exit_handler(confirmed=0, pending=900, needed=894), c_wait)

        def c_live(p, pr, calls):
            open_exit(p)
            p.fill("#ex-dest", TB)
            want(pr, "test address on real money", p.inner_text("#ex-dest-note"), "test-network address, but this server uses real Bitcoin")
            want(pr, "tells them what to use", p.inner_text("#ex-dest-note"), "bc1")
            p.fill("#ex-dest", "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4")
            want(pr, "real address accepted on real money", p.inner_text("#ex-dest-note"), "Looks like a regular Bitcoin address")

        ok &= run_case(pw, "emergency withdrawal: on a real-money page a test address is caught", exit_handler(mode="live"), c_live)

        def unpriceable_handler():
            base = exit_handler()
            def h(path, req, calls):
                if path == "/admin/exit/status":
                    return 200, {"min_exit_sats": 50000, "ark_sats": 500000, "fee": None, "onchain_confirmed_sats": 0, "onchain_pending_sats": 0,
                                 "deposit_needed_sats": None, "deadline": 1900000000, "asp_connected": True, "two_step_on": True, "allowed": False,
                                 "refusal": "The wallet cannot work out the fee yet for some of your coins. This page asks the server to refresh them automatically.",
                                 "unpriceable": True, "preparing_since": None, "in_progress_since": None, "live": [], "claimable": False, "destination": None, "opted_in": True, "reserve_floor_sats": 5000}
                if path == "/admin/exit/prepare":
                    return 200, {"started": True}
                return base(path, req, calls)
            return h

        def c_unpriceable(p, pr, calls):
            open_exit(p)
            p.wait_for_timeout(3500)  # the page re-reads after asking for the refresh
            want(pr, "says why the fee is missing", p.inner_text("#ex-refusal"), "cannot work out the fee yet")
            want(pr, "hover explains more", p.get_attribute("#ex-refusal", "title") or "", "Lightning")
            if count(calls, "POST", "/admin/exit/prepare") != 1: pr.append("the refresh should be asked for once by itself, not on every refresh of the page")
            if not p.is_disabled("#ex-start"): pr.append("Start must stay grey while the fee cannot be worked out")

        ok &= run_case(pw, "emergency withdrawal: unpriceable coins are refreshed automatically, with a hover explanation", unpriceable_handler(), c_unpriceable)

        def preset_handler(switched_off=False, mode="test", confirmed=0, pending=0, target=5000):
            base = exit_handler(mode=mode)
            def h(path, req, calls):
                if path == "/admin/exit/status":
                    return 200, {"min_exit_sats": 50000, "ark_sats": 5000, "fee": {"broadcast_sat": 300, "claim_sat": 50, "total_sat": 350, "txs_to_broadcast": 1},
                                 "onchain_confirmed_sats": confirmed, "onchain_pending_sats": pending, "deposit_needed_sats": 0, "deadline": 1900000000,
                                 "asp_connected": True, "two_step_on": True, "allowed": False, "refusal": "Not worth it right now.", "unpriceable": False,
                                 "switched_off": switched_off, "reserve_min_sats": 1500, "reserve_floor_sats": 5000, "reserve_target_sats": target, "reserve_high_sats": 10000, "opted_in": True, "in_progress_since": None, "live": [], "claimable": False, "destination": None}
                return base(path, req, calls)
            return h

        def c_preset(p, pr, calls):
            open_exit(p)
            want(pr, "heading", p.inner_text("#ex-deposit"), "Keep fee money on the server")
            rows = p.inner_text("#ex-fee-rows")
            want(pr, "on the server", rows, "On the server now")
            want(pr, "still to send, the recommended amount", rows, "5,000")
            want(pr, "still to send", rows, "Still to send")
            for gone in ("The server keeps at least", "Recommended", "10,000"):
                if gone in rows: pr.append("only what matters is shown, not: " + gone)
            want(pr, "asks for the amount, plainly", p.inner_text("#ex-fee-verdict"), "Please send 5,000")
            want(pr, "address shows", p.inner_text("#ex-addr"), TB)
            if p.inner_text("#ex-deposit-need").strip(): pr.append("no extra explanation paragraph")
            if not p.is_disabled("#ex-start") if p.is_visible("#ex-start") else False: pr.append("Start must stay grey")

        ok &= run_case(pw, "emergency withdrawal: while on, the server asks for 5,000 sats of fee money", preset_handler(), c_preset)

        def c_preset_done(p, pr, calls):
            open_exit(p)
            want(pr, "done", p.inner_text("#ex-fee-verdict"), "Set aside")
            if p.is_visible("#ex-addr-box"): pr.append("no address needed once it is set aside")
            if count(calls, "POST", "/admin/exit/deposit-address") != 0: pr.append("no address should be fetched when none is needed")
            # The fee-money block shows only what matters: on the server, still to send, the verdict.
            fee = p.inner_text("#ex-deposit")
            for gone in ("The server keeps at least", "Recommended", "Why?"):
                if gone in fee: pr.append("the fee-money block should not show: " + gone)
            want(pr, "on the server row", fee, "On the server now")
            want(pr, "still to send row", fee, "Still to send")
            # The row is listed from the start; at the floor there is nothing to take back.
            if not p.is_visible("#ex-left-box"): pr.append("the take-back row should be listed while it is on")
            want(pr, "nothing to take back, said plainly", p.inner_text("#ex-left-box"), "nothing above that to take back")
            if not p.is_disabled("#ex-left"): pr.append("the take-back button should be off with nothing above the floor")

        ok &= run_case(pw, "emergency withdrawal: fee money already set aside", preset_handler(confirmed=5000), c_preset_done)

        def c_preset_min(p, pr, calls):
            open_exit(p)
            want(pr, "asks only for the difference", p.inner_text("#ex-fee-verdict"), "Please send 2,000")

        ok &= run_case(pw, "emergency withdrawal: above the 5,000 floor but below the recommendation", preset_handler(confirmed=6000, target=8000), c_preset_min)

        def c_preset_below(p, pr, calls):
            open_exit(p)
            want(pr, "asks for the rest", p.inner_text("#ex-fee-verdict"), "Please send 3,000")
            want(pr, "state line warns", p.inner_text("#exo-state"), "please add")

        ok &= run_case(pw, "emergency withdrawal: below the 5,000 floor asks for the rest", preset_handler(confirmed=2000), c_preset_below)

        def c_off(p, pr, calls):
            open_exit(p)
            if p.is_visible("#ex-deposit"): pr.append("no fee-money prompt where the withdrawal is switched off")

        ok &= run_case(pw, "emergency withdrawal: switched off on real money shows no fee-money prompt", preset_handler(switched_off=True, mode="live"), c_off)

        # ---- the emergency withdrawal is opt-in; what is kept; the send minimum with its hard floors
        def pay_view(kind="ark", **over):
            d = {"address": ARK if kind == "ark" else TB, "kind": kind,
                 "sweep_min_sats": 1500 if kind == "ark" else 50000, "sweep_min_floor_sats": 1500 if kind == "ark" else 50000,
                 "sweep_min_is_custom": False, "ark_min_floor_sats": 1500, "onchain_min_floor_sats": 50000,
                 "exit_opted_in": False, "exit_min_sats": 50000, "small_coin_sats": 1300, "live": False, "set_by_server_config": False}
            d.update(over)
            return d

        def pay_handler(kind="ark", opted=False, two_step=True, confirmed=0, running=False, **over):
            base = exit_handler(confirmed=confirmed, needed=0)
            def h(path, req, calls):
                if path == "/api/v1/payout":
                    return 200, pay_view(kind, exit_opted_in=opted, **over)
                if path == "/admin/payout/min":
                    b = json.loads(req.post_data)
                    return 200, pay_view(kind, sweep_min_sats=b["min_sats"] or (1500 if kind == "ark" else 50000), sweep_min_is_custom=b["min_sats"] is not None)
                if path == "/admin/exit/optin":
                    b = json.loads(req.post_data)
                    return 200, {"opted_in": b["on"], "message": "Turned on." if b["on"] else "Turned off."}
                if path == "/admin/exit/status":
                    code, body = base(path, req, calls)
                    body["opted_in"] = opted
                    body["two_step_on"] = two_step
                    if running:
                        body["in_progress_since"] = 1900000000 - 3600
                        body["live"] = [{"vtxo_id": "abcdef0123456789", "state": "processing", "words": "sending its transactions"}]
                    return code, body
                return base(path, req, calls)
            return h

        def open_payout(p):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(300)
            p.evaluate("document.getElementById('fold-payout').open = true; document.getElementById('fold-when').open = true"); p.wait_for_timeout(500)

        def posted(calls, path):
            return json.loads([c for c in calls if c[1] == path][-1][2])

        def c_min_ark(p, pr, calls):
            open_payout(p)
            if not p.is_visible("#min-box"): pr.append("the send-minimum box should show")
            for w in ("at least 1,500 sats", "(the default, which is also the lowest we allow)", "sends all of the money"):
                want(pr, "now line", p.inner_text("#min-now"), w)
            want(pr, "why line", p.inner_text("#min-why"), "1,500 sats is the lowest to ensure reliability.")
            if "Why 1,500" in p.inner_text("#min-why") or "all of it at once" in p.inner_text("#min-why"): pr.append("the long explanation is gone")
            want(pr, "manual note", p.inner_text("#sweep-box"), "under 1,300 sats")
            if p.is_visible("#min-reset"): pr.append("no reset button on the default")
            # Under the floor: refused on the page with a plain reason, nothing is sent.
            # Typed and Save clicked straight away (the box loses focus on that click: nothing
            # may move the button from under it).
            p.fill("#min-pw", "pw"); p.fill("#min-new", "1000"); p.click("#min-go"); p.wait_for_timeout(400)
            for w in ("1,000 sats is lower than the smallest amount we allow", "1,500 sats", "get stuck", "Please type 1,500 sats or more"):
                want(pr, "floor refusal", p.inner_text("#min-msg"), w)
            if count(calls, "POST", "/admin/payout/min"): pr.append("nothing is sent under the floor")
            p.fill("#min-new", "1499"); p.wait_for_timeout(1000)
            want(pr, "explained while typing", p.inner_text("#min-usd"), "lower than the smallest amount we allow")
            # Exactly the floor and above save, as the Ark kind.
            p.fill("#min-new", "3000"); p.wait_for_timeout(1000)
            if p.inner_text("#min-usd"): pr.append("an allowed Ark amount must not warn")
            p.click("#min-go"); p.wait_for_timeout(500)
            b = posted(calls, "/admin/payout/min")
            if b.get("kind") != "ark" or b.get("min_sats") != 3000 or b.get("admin_password") != "pw": pr.append(f"wrong body {b}")
            want(pr, "saved", p.inner_text("#min-msg"), "Saved")

        ok &= run_case(pw, "settings: an Ark payout address sends everything at 1,500 sats or more, with a hard floor", pay_handler("ark"), c_min_ark)

        def c_min_chain(p, pr, calls):
            open_payout(p)
            want(pr, "now line", p.inner_text("#min-now"), "at least 50,000 sats")
            for w in ("recommend much more", "network fee that can be high and changes a lot", "Ark payout address is almost free"):
                want(pr, "why line", p.inner_text("#min-why"), w)
            p.fill("#min-pw", "pw"); p.fill("#min-new", "49999"); p.click("#min-go"); p.wait_for_timeout(400)
            for w in ("49,999 sats is lower than the smallest amount we allow for on-chain sends", "50,000 sats", "network fee", "Please type 50,000 sats or more", "Ark payout address"):
                want(pr, "floor refusal", p.inner_text("#min-msg"), w)
            if count(calls, "POST", "/admin/payout/min"): pr.append("nothing is sent under the floor")
            p.fill("#min-new", "60000"); p.wait_for_timeout(1000)
            want(pr, "low warning", p.inner_text("#min-usd"), "We recommend much more")
            p.click("#min-go"); p.wait_for_timeout(500)
            b = posted(calls, "/admin/payout/min")
            if b.get("kind") != "onchain" or b.get("min_sats") != 60000: pr.append(f"wrong body {b}")
            p.fill("#min-new", "500000"); p.wait_for_timeout(1000)
            if p.inner_text("#min-usd"): pr.append("a high amount must not warn")

        ok &= run_case(pw, "settings: an on-chain payout address has a hard 50,000 floor, a warning and an explanation", pay_handler("onchain"), c_min_chain)

        def c_min_custom(p, pr, calls):
            open_payout(p)
            want(pr, "custom line", p.inner_text("#min-now"), "at least 250,000 sats")
            want(pr, "custom line", p.inner_text("#min-now"), "(your setting)")
            if not p.is_visible("#min-reset"): pr.append("a reset button should show for a custom value")
            p.fill("#min-pw", "pw"); p.click("#min-reset"); p.wait_for_timeout(500)
            b = posted(calls, "/admin/payout/min")
            if b.get("min_sats") is not None or b.get("kind") != "onchain": pr.append(f"reset must send null for its kind: {b}")

        ok &= run_case(pw, "settings: a custom send minimum can be reset to the default", pay_handler("onchain", sweep_min_sats=250000, sweep_min_is_custom=True), c_min_custom)

        def c_optin_off(p, pr, calls):
            open_exit(p)
            if not p.is_visible("#ex-off-box"): pr.append("the turned-off panel should show")
            if p.is_visible("#ex-on-box"): pr.append("the turned-on panel must stay hidden")
            for sel in ("#ex-deposit", "#ex-start-box", "#ex-running", "#ex-left-box"):
                if p.is_visible(sel): pr.append(f"{sel} must stay hidden while it is off")
            if p.inner_text("#ex-facts"): pr.append("no exit figures while it is off")
            for w in ("turned off", "5,000 sats of regular Bitcoin", "always takes out everything"):
                want(pr, "off text", p.inner_text("#ex-off-box"), w)
            if p.is_visible("#exo-twostep"): pr.append("the two-step note is only for when it is off")
            p.fill("#exo-pw", "pw"); p.fill("#exo-code", "123456"); p.click("#exo-on"); p.wait_for_timeout(500)
            b = posted(calls, "/admin/exit/optin")
            if b != {"on": True, "admin_password": "pw", "code": "123456"}: pr.append(f"wrong body {b}")
            want(pr, "reply shown", p.inner_text("#exo-msg"), "Turned on")

        ok &= run_case(pw, "emergency withdrawal: it is opt-in, off until the owner turns it on", pay_handler("ark", opted=False), c_optin_off)

        def c_optin_no2fa(p, pr, calls):
            open_exit(p)
            if not p.is_visible("#exo-twostep"): pr.append("without two-step sign-in the page should say it is needed")
            want(pr, "note", p.inner_text("#exo-twostep"), "two-step sign-in")

        ok &= run_case(pw, "emergency withdrawal: without two-step sign-in the opt-in says why it cannot be used yet", pay_handler("ark", opted=False, two_step=False), c_optin_no2fa)

        def c_off_leftover(p, pr, calls):
            open_exit(p)
            if not p.is_visible("#ex-left-box"): pr.append("while it is off the fee money can be taken back")
            if not p.is_visible("#exl-dest") or not p.is_visible("#exl-pw"): pr.append("the address, password and code boxes should show for it")
            want(pr, "explained", p.inner_text("#ex-left-box"), "takes back all of the fee money")
            want(pr, "button", p.inner_text("#ex-left"), "Send leftover to my address")

        ok &= run_case(pw, "emergency withdrawal: turned off, the fee money on the server can be sent out", pay_handler("ark", opted=False, confirmed=7000), c_off_leftover)

        def c_running_while_off(p, pr, calls):
            open_exit(p)
            if not p.is_visible("#ex-running"): pr.append("a withdrawal already running always shows")
            if p.is_visible("#ex-off-box"): pr.append("no turn-on panel while one is running")

        ok &= run_case(pw, "emergency withdrawal: one that is running shows whatever the switch says", pay_handler("ark", opted=False, running=True), c_running_while_off)

        def c_optin_on(p, pr, calls):
            open_exit(p)
            open_payout(p)
            p.evaluate("document.getElementById('ex-box').open = true"); p.wait_for_timeout(700)
            if not p.is_visible("#ex-on-box"): pr.append("the turned-on panel should show")
            if p.is_visible("#ex-off-box"): pr.append("the turn-on panel must be hidden")
            want(pr, "state", p.inner_text("#exo-state"), "keeps at least 5,000 sats of regular Bitcoin")
            # 7,000 confirmed while on: what is above the 5,000 floor can be sent back.
            if not p.is_visible("#ex-left-box"): pr.append("the part above 5,000 can be sent back while on")
            want(pr, "send-back button", p.inner_text("#ex-left"), "Send back what is above 5,000 sats")
            want(pr, "send-back note", p.inner_text("#ex-left-note"), "At least 5,000 sats stays here")
            # There is no way to leave Ark money on the server for it.
            if p.query_selector("#cap-box") or p.query_selector("#cap-new"): pr.append("no amount-to-keep box any more")
            # One plain next step, and the start and turn-off sections are folded rows.
            if not p.inner_text("#ex-next").strip(): pr.append("a next-step line should show")
            if not p.is_visible("#ex-start-fold") or not p.is_visible("#ex-off-fold"): pr.append("the start and turn-off folds should show while on")
            # Turning it off asks first; confirming sends it.
            p.fill("#exoff-pw", "pw"); p.click("#exo-off-go")
            want(pr, "confirm title", p.inner_text("#dlg-title"), "Turn off the emergency withdrawal?")
            p.click("#dlg-back button:text-is(\"Keep it on\")"); p.wait_for_timeout(100)
            if count(calls, "POST", "/admin/exit/optin"): pr.append("nothing is sent before confirming")
            p.click("#exo-off-go"); p.click("#dlg-back .btns button:last-child"); p.wait_for_timeout(500)
            b = posted(calls, "/admin/exit/optin")
            if b.get("on") is not False or b.get("admin_password") != "pw": pr.append(f"wrong body {b}")

        ok &= run_case(pw, "emergency withdrawal: turned on, it keeps fee money, shows a next step, and can be turned off", pay_handler("ark", opted=True, confirmed=7000), c_optin_on)

        # --- optional first test payment on Home
        def tp_handler(paid=False, mode="live"):
            def h(path, req, calls):
                if path == "/api/v1/admin/status":
                    return 200, {"checks": [], "counters": {}, "wallet": {}, "mode": mode, "usd_per_btc": 67000}
                if path == "/api/v1/invoices":
                    return 200, ([{"id": "x", "status": "paid"}] if paid and "status=paid" in req.url else [])
                return signed_in(path, req, calls)
            return h

        def c_tp_shown(p, pr, calls):
            p.wait_for_timeout(300)
            if not p.is_visible("#test-prompt"): pr.append("the optional test-payment card should show before any payment"); return
            want(pr, "title says optional", p.inner_text("#test-prompt"), "not done yet (optional)")
            want(pr, "says 1,000 sats", p.inner_text("#test-prompt"), "1,000 sats")
            want(pr, "says Lightning", p.inner_text("#test-prompt"), "Lightning")
            want(pr, "real money explained", p.inner_text("#test-prompt"), "real money")
            p.click("#test-prompt button:text-is(\"Try a test payment\")"); p.wait_for_timeout(200)
            if not p.is_visible("#v-orders"): pr.append("Try should open the Payments tab")
            if p.input_value("#tp-sats") != "1000": pr.append("amount should be 1000")
            p.click('#tabs button[data-v="home"]'); p.wait_for_timeout(300)
            p.click("#test-prompt button:text-is(\"Skip for now\")")
            if p.is_visible("#test-prompt"): pr.append("Skip should hide the card")
            p.reload(); p.wait_for_timeout(500)
            if p.is_visible("#test-prompt"): pr.append("a skipped card should stay hidden on reload")

        ok &= run_case(pw, "test payment: optional card, try and skip", tp_handler(), c_tp_shown)

        def c_tp_done(p, pr, calls):
            p.wait_for_timeout(300)
            if p.is_visible("#test-prompt"): pr.append("no test-payment card once a payment has been paid")

        ok &= run_case(pw, "test payment: hidden once a payment is paid", tp_handler(paid=True), c_tp_done)

        def c_tp_play(p, pr, calls):
            p.wait_for_timeout(300)
            want(pr, "play money wording", p.inner_text("#test-prompt"), "play money")

        ok &= run_case(pw, "test payment: play-money wording on a test server", tp_handler(mode="test"), c_tp_play)

        # --- weekly wallet check: a new server waits a week
        def recon_handler(due, last, nxt):
            def h(path, req, calls):
                if path == "/admin/reconcile/status":
                    return 200, {"paid_orders": 2, "swept_sats": 0, "due": due, "days": 7, "paid_sats": 2000, "last_checked_at": last, "next_due_at": nxt}
                return signed_in(path, req, calls)
            return h

        def c_recon_wait(p, pr, calls):
            p.wait_for_timeout(300)
            t = p.inner_text("#recon")
            want(pr, "says the first check is not due yet", t, "your first one is due")
            want(pr, "offers a check now", t, "Tap to check now")
            if "Time for your weekly wallet check" in t: pr.append("a new server must not be told it is time yet")
            if "done" in t.lower(): pr.append("must not say 'done' when no check has happened")

        ok &= run_case(pw, "weekly wallet check: not due in a server's first week", recon_handler(False, None, 1900000000), c_recon_wait)

        def c_recon_due(p, pr, calls):
            p.wait_for_timeout(300)
            want(pr, "due card", p.inner_text("#recon"), "Time for your weekly wallet check")

        ok &= run_case(pw, "weekly wallet check: due after a week", recon_handler(True, None, 1700000000), c_recon_due)

        # --- a slow start-up session answer must not undo a Pause click
        def pause_race(path, req, calls):
            if path == "/admin/session":
                return 200, {"authenticated": True, "csrf": "x", "twofa": False, "paused": False}
            if path == "/admin/pause":
                return 200, {"paused": True}
            return signed_in(path, req, calls)

        def c_pause_race(p, pr, calls):
            # Hold the next session check (opening Settings starts one), click Pause,
            # then let the old answer in.
            p.evaluate("""() => { const real = window.fetch; window.__held = false; window.__release = null;
              window.fetch = function (u, o) {
                if (String(u).indexOf('/admin/session') >= 0 && !window.__held) {
                  window.__held = true;
                  return new Promise(function (res) { window.__release = function () { res(real.call(window, u, o)); }; });
                }
                return real.call(window, u, o);
              }; }""")
            p.click('#tabs button[data-v="set"]')
            p.evaluate("document.querySelectorAll('#v-set details.fold').forEach(function(d){d.open=true})")
            p.wait_for_function("() => window.__held === true", timeout=5000)
            p.get_by_role("button", name="Pause new payments").click()
            p.wait_for_function("() => document.getElementById('pause-card').textContent.indexOf('Paused') >= 0", timeout=5000)
            p.evaluate("window.__release && window.__release()")
            p.wait_for_timeout(600)
            if "Paused" not in p.inner_text("#pause-card"): pr.append("a late session answer must not undo the owner's Pause click")

        ok &= run_case(pw, "pause: a late start-up answer cannot undo the click", pause_race, c_pause_race)


        # --- phone alerts: "Set up" must visibly lead somewhere
        def phone_handler(fail, start="undecided"):
            state = {"s": start}
            def h(path, req, calls):
                if path == "/admin/alerts/status":
                    return 200, {"state": state["s"], "server": "https://ntfy.sh", "default_server": "https://ntfy.sh", "topic": state.get("topic", "ebp-faketopic123"), "activity": "daily", "weekly": state.get("weekly", "on")}
                if path == "/admin/alerts/weekly":
                    state["weekly"] = "on" if json.loads(req.post_data or "{}").get("on") else "off"
                    return 200, {"state": state["s"], "server": "https://ntfy.sh", "default_server": "https://ntfy.sh", "topic": state.get("topic", "ebp-faketopic123"), "activity": "daily", "weekly": state["weekly"]}
                if path == "/admin/alerts/enable":
                    if fail: return 500, {"error": {"message": "Could not reach the alerts server."}}
                    state["s"] = "on"; return 200, {"ok": True}
                if path == "/admin/alerts/disable":
                    state["s"] = "off"; return 200, {"ok": True}
                if path == "/admin/alerts/new-topic":
                    body = json.loads(req.post_data or "{}")
                    if body.get("admin_password") != "my password": return 400, {"error": {"message": "that admin password isn't right"}}
                    state["topic"] = "ebp-brandnewtopic456"; return 200, {"ok": True}
                return signed_in(path, req, calls)
            return h

        def c_phone_ok(p, pr, calls):
            p.wait_for_timeout(300)
            if not p.is_visible("#phone-home"): pr.append("the alerts question should show on Home"); return
            p.click("#phone-home button:text-is(\"Set up phone alerts\")"); p.wait_for_timeout(600)
            if not p.is_visible("#v-alerts"): pr.append("Set up should take the owner to the Alerts tab, where the steps are")
            if p.locator("#v-set #phone-set").count(): pr.append("phone alerts must not also sit in Settings")
            if not p.is_visible("#phone-set"): pr.append("the phone alerts section should be opened for the owner")
            # Pressing Set up asked for the steps, so that row is open; the other two stay closed.
            if not p.evaluate("document.getElementById('phone-main').open"): pr.append("Set up should open the phone steps row")
            if p.evaluate("document.getElementById('phone-ownserver').open") or p.evaluate("document.getElementById('phone-newtopic').open"): pr.append("Set up must not open the own-server or new-topic rows")
            if not p.is_visible("#phone-topic"): pr.append("the topic box should be on the page after Set up")
            # The topic name is a secret: dots until the owner presses Show, and the name is not on
            # the page at all while hidden (a screenshot or a shared screen must not give it away).
            def topic_text(): return p.eval_on_selector("#phone-topic", "e => e.textContent")
            if "faketopic" in topic_text() or "faketopic" in p.inner_text("#phone-set"): pr.append("the topic name must be hidden until Show is pressed")
            want(pr, "the Show button is offered", p.inner_text("#phone-topic-show"), "Show topic name")
            want(pr, "the steps say how to see the name", p.inner_text("#phone-set"), "press \"Show topic name\"")
            if "ebp-faketopic123" in p.content(): pr.append("while hidden, the topic name is nowhere in the page, not even in a link's address")
            if p.get_attribute("#phone-open-ntfy", "href") is not None: pr.append("the open in ntfy link has no address until it is pressed")
            if p.get_attribute("#phone-open-ntfy", "tabindex") != "0": pr.append("the open in ntfy link can still be reached with the keyboard")
            p.click("#phone-topic-show"); p.wait_for_timeout(150)
            want(pr, "Show reveals the topic name", p.inner_text("#phone-topic"), "ebp-faketopic123")
            want(pr, "the button now offers to hide it", p.inner_text("#phone-topic-show"), "Hide topic name")
            p.click("#phone-topic-show"); p.wait_for_timeout(150)
            if "faketopic" in topic_text(): pr.append("Hide must take the topic name off the page again")
            want(pr, "the button offers Show again", p.inner_text("#phone-topic-show"), "Show topic name")
            # Copy gives the real name even while it is hidden, and shows nothing on the screen.
            p.evaluate("window.__copied = null; Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: function (t) { window.__copied = t; return Promise.resolve(); } } })")
            p.click("#phone-topic-copy"); p.wait_for_timeout(200)
            if p.evaluate("window.__copied") != "ebp-faketopic123": pr.append(f"Copy must copy the real topic name, copied {p.evaluate('window.__copied')!r}")
            want(pr, "Copy says it copied", p.inner_text("#phone-topic-copy"), "Copied")
            if "faketopic" in topic_text(): pr.append("Copy must not reveal the topic name on the screen")
            want(pr, "steps are shown", p.inner_text("#phone-set"), "install the free")
            if p.locator("#phone-set img").count(): pr.append("no QR code in the phone-alert steps (a scanner cannot open ntfy:// links)")
            want(pr, "tap link kept", p.inner_text("#phone-set"), "open in ntfy")
            # A new topic name: a clear warning first, two deliberate steps, and nothing is sent
            # until the second one.
            p.click("#phone-newtopic > summary"); p.wait_for_timeout(200)
            want(pr, "new-topic warning", p.inner_text("#phone-newtopic"), "your phone will stop getting alerts until you subscribe it to the new name")
            want(pr, "new-topic warning says the old name goes silent", p.inner_text("#phone-newtopic"), "anyone who knew the old name hears nothing")
            if p.is_visible("#phone-newtopic-go"): pr.append("the confirm button must stay hidden until the owner asks for a new topic")
            p.click("#phone-newtopic button:text-is(\"Make a new topic name\")"); p.wait_for_timeout(200)
            if not p.is_visible("#phone-newtopic-go"): pr.append("asking for a new topic should show the confirm button")
            if any(c[1] == "/admin/alerts/new-topic" for c in calls): pr.append("nothing may be sent before the owner confirms")
            p.click("#phone-newtopic button:text-is(\"Cancel\")"); p.wait_for_timeout(200)
            if p.is_visible("#phone-newtopic-go"): pr.append("Cancel should hide the confirm button")
            if any(c[1] == "/admin/alerts/new-topic" for c in calls): pr.append("Cancel must send nothing")
            p.click("#phone-newtopic button:text-is(\"Make a new topic name\")"); p.wait_for_timeout(200)
            # Same layout as the payout address: the admin password first, then (only with two-step
            # sign-in) the code, then the buttons.
            labels = p.eval_on_selector_all("#phone-newtopic-box label", "els => els.map(e => e.textContent)")
            if not labels or labels[0] != "Admin password": pr.append(f"the admin password must come first, saw {labels}")
            if p.is_visible("#nt-code"): pr.append("no code box while two-step sign-in is off")
            if p.get_attribute("#nt-pw", "type") != "password": pr.append("the password box must hide what is typed")
            p.click("#phone-newtopic-go"); p.wait_for_timeout(500)
            want(pr, "a wrong or empty password is refused in place", p.inner_text("#phone-newtopic-msg"), "admin password isn't right")
            if p.is_disabled("#phone-newtopic-go"): pr.append("the button must work again after a refusal")
            if "faketopic" in topic_text(): pr.append("a refusal must not reveal the topic name")
            p.click("#phone-topic-show"); p.wait_for_timeout(150)
            want(pr, "the old topic is still the current one after a refusal", p.inner_text("#phone-topic"), "ebp-faketopic123")
            p.fill("#nt-pw", "my password"); p.click("#phone-newtopic-go"); p.wait_for_timeout(700)
            if not any(c[1] == "/admin/alerts/new-topic" for c in calls): pr.append("confirming should ask the server for a new topic")
            if json.loads([c for c in calls if c[1] == "/admin/alerts/new-topic"][-1][2]).get("admin_password") != "my password": pr.append("the admin password must be sent")
            # Drawing the section again hides the name again (it was shown a moment ago), the new
            # one included.
            if "faketopic" in topic_text() or "brandnewtopic" in topic_text(): pr.append("after a new topic the name must start hidden again")
            p.click("#phone-topic-show"); p.wait_for_timeout(150)
            want(pr, "new topic shown after Show", p.inner_text("#phone-topic"), "ebp-brandnewtopic456")
            if not p.is_visible("#phone-moved"): pr.append("after the change the owner must be told to subscribe to the new name")
            else: want(pr, "subscribe note", p.inner_text("#phone-moved"), "subscribe to it in the ntfy app now")
            # Opening the tab again draws the section again; the note must survive that.
            p.click('#tabs button[data-v="home"]'); p.wait_for_timeout(300)
            p.click('#tabs button[data-v="alerts"]'); p.wait_for_timeout(500)
            if not p.is_visible("#phone-moved"): pr.append("the subscribe note must stay in view until a test alert is sent, even with the rows closed")
            if p.evaluate("document.getElementById('phone-main').open"): pr.append("opening the tab again must close the phone steps row again")
            if p.is_visible("#phone-topic"): pr.append("nothing inside a closed row may show")
            want(pr, "the note says how to see the new name", p.inner_text("#phone-moved"), "Show topic name")
            if "brandnewtopic" in topic_text(): pr.append("opening the tab again must hide the topic name again")

        def c_phone_fail(p, pr, calls):
            p.wait_for_timeout(300)
            p.click("#phone-home button:text-is(\"Set up phone alerts\")"); p.wait_for_timeout(500)
            if not p.is_visible("#phone-home"): pr.append("on failure the card must stay so the owner can retry")
            want(pr, "failure explained", p.inner_text("#phone-home"), "Could not reach the alerts server")
            if p.is_disabled("#phone-home button:text-is(\"Set up phone alerts\")"): pr.append("the button must work again after a failure")

        ok &= run_case(pw, "phone alerts: Set up leads to the steps on the Alerts tab", phone_handler(False), c_phone_ok)
        ok &= run_case(pw, "phone alerts: a failed Set up says so and can be retried", phone_handler(True), c_phone_fail)

        # --- phone alerts, already on: three rows, all closed until opened
        def c_phone_rows(p, pr, calls):
            p.click('#tabs button[data-v="alerts"]'); p.wait_for_timeout(600)
            rows = p.eval_on_selector_all("#phone-set > details.fold", "els => els.map(e => ({id: e.id, open: e.open, title: e.querySelector('summary .ft').textContent, sentence: e.querySelector('summary .fs').textContent}))")
            if [r["id"] for r in rows] != ["phone-main", "phone-ownserver", "phone-newtopic"]: pr.append(f"the Alerts tab should show three rows, saw {[r['id'] for r in rows]}"); return
            for r in rows:
                if r["open"]: pr.append("every row must start closed: " + r["id"])
                if not r["title"].strip(): pr.append("a row needs a title: " + r["id"])
                if not r["sentence"].strip().endswith("."): pr.append("a row needs a one-sentence summary: " + r["id"])
            if p.locator("#phone-set").evaluate("e => e.classList.contains('card')"): pr.append("the rows are the cards, the section itself must not be a card")
            for sel in ("#phone-topic", "#phone-activity", "#phone-server", "#phone-newtopic-go", "#phone-topic-show"):
                if p.is_visible(sel): pr.append("nothing inside a closed row may show: " + sel)
            # Opening one row opens only that row.
            p.click("#phone-main > summary"); p.wait_for_timeout(200)
            if not p.is_visible("#phone-topic-show"): pr.append("opening the first row should show its buttons")
            if p.is_visible("#phone-server") or p.is_visible("#phone-newtopic-go"): pr.append("opening one row must not open the others")
            p.click("#phone-main > summary"); p.wait_for_timeout(200)
            if p.is_visible("#phone-topic-show"): pr.append("pressing the row again should close it")
            # The own-server row has its own box and its own message, so a refusal is never hidden
            # inside another, closed row.
            p.click("#phone-ownserver > summary"); p.wait_for_timeout(200)
            if not p.is_visible("#phone-server"): pr.append("the own-server row should show its address box")
            if p.is_visible("#phone-server-code"): pr.append("no code box while two-step sign-in is off")
            if p.is_visible("#phone-main .card"): pr.append("the first row must stay closed")
            p.fill("#phone-server", "https://ntfy.example.com")
            p.click('#phone-ownserver button:text-is("Save server")'); p.wait_for_timeout(500)
            sent = [c for c in calls if c[1] == "/admin/alerts/enable"]
            b = json.loads(sent[-1][2] or "{}") if sent else {}
            if b.get("server") != "https://ntfy.example.com": pr.append(f"the server address must be sent, sent {b}")
            if not p.is_visible("#phone-server-msg"): pr.append("a refusal must show inside the own-server row")
            else: want(pr, "refusal text", p.inner_text("#phone-server-msg"), "Could not reach the alerts server")
            if p.is_disabled('#phone-ownserver button:text-is("Save server")'): pr.append("Save server must work again after a refusal")

        def c_weekly(p, pr, calls):
            p.click('#tabs button[data-v="alerts"]'); p.wait_for_timeout(600)
            try: p.wait_for_load_state("networkidle", timeout=5000)
            except Exception: pass
            p.evaluate("document.querySelectorAll('#v-alerts details.fold').forEach(function(d){d.open=true})"); p.wait_for_timeout(200)
            if not p.is_visible("#phone-weekly"): pr.append("the Monday summary switch is in the first row"); return
            if not p.is_checked("#phone-weekly"): pr.append("the Monday summary is on by default")
            p.click("#phone-weekly"); p.wait_for_timeout(400)
            sent = [json.loads(d or "{}") for m, path, d in calls if path == "/admin/alerts/weekly"]
            if sent != [{"on": False}]: pr.append(f"turning it off tells the server once: {sent}")
            if "No Monday summary" not in p.inner_text("#phone-set"): pr.append("it says the choice was saved")
        ok &= run_case(pw, "phone alerts: a Monday summary, on by default, can be turned off", phone_handler(False, start="on"), c_weekly)
        ok &= run_case(pw, "phone alerts: three rows, all closed until opened, each with its own boxes", phone_handler(True, "on"), c_phone_rows)

        # --- Settings: every section is one folded row: a title and one sentence
        def c_settings_folded(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(500)
            folds = p.query_selector_all("#v-set details.fold:not(#ex-box details.fold)")
            if len(folds) != 14: pr.append(f"expected 14 folded sections, saw {len(folds)}")
            for d in folds:
                name = d.get_attribute("id") or "?"
                if d.evaluate("e => e.open"): pr.append("every section must start folded: " + name)
                if not d.query_selector("summary .ft").inner_text().strip(): pr.append("a folded row needs a title: " + name)
                if not d.query_selector("summary .fs").inner_text().strip().endswith("."): pr.append("a folded row needs a one-sentence summary: " + name)
                if d.query_selector("summary .fo") or d.query_selector("summary .fc"): pr.append("no Expand/Collapse words any more, the whole row opens it: " + name)
                if d.evaluate("e => e.previousElementSibling && e.previousElementSibling.tagName === 'H2' && e.previousElementSibling.textContent !== 'Settings'"): pr.append("the title must be inside the row, not a separate heading: " + name)
                if not d.evaluate("e => getComputedStyle(e).getPropertyValue('--ic').trim().startsWith('url(')"): pr.append("every Settings row needs an icon (--ic in dashboard.css): " + name)
            if p.locator("#v-set #phone-set").count(): pr.append("phone alerts belong on the Alerts tab, not in Settings")
            if p.is_visible("#pause-card") or p.is_visible("#pw-save") or p.is_visible("#bk-go"):
                pr.append("section contents must be hidden until opened")
            row = p.evaluate("() => document.querySelector('#fold-pause > summary').getBoundingClientRect().height")
            if row > 120: pr.append(f"a folded row should be compact, it is {row}px tall")
            p.click("#fold-pause > summary"); p.wait_for_timeout(200)
            if not p.is_visible("#pause-card"): pr.append("clicking the row should show the section")
            want(pr, "the sentence stays on the row", p.inner_text("#fold-pause > summary"), "Stops customers")
            if p.is_visible("#pw-save"): pr.append("opening one section must not open the others")
            p.click("#fold-pause > summary"); p.wait_for_timeout(200)
            if p.is_visible("#pause-card"): pr.append("clicking again should hide it")
            p.click('#tabs button[data-v="alerts"]'); p.wait_for_timeout(400)
            if not p.is_visible("#phone-set"): pr.append("the Alerts tab should show the phone alerts section")

        ok &= run_case(pw, "settings: compact folded rows with one sentence each, phone alerts on the Alerts tab", signed_in, c_settings_folded)

        # Leaving Settings folds every section again.
        def c_settings_refold(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(400)
            p.click("#fold-pause > summary"); p.wait_for_timeout(200)
            p.evaluate("document.getElementById('ex-box').open = true"); p.wait_for_timeout(200)
            if not p.evaluate("document.getElementById('fold-pause').open"): pr.append("the test needs a section open first")
            p.click('#tabs button[data-v="home"]'); p.wait_for_timeout(300)
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(400)
            still = p.evaluate("Array.from(document.querySelectorAll('#v-set details')).filter(d => d.open).map(d => d.id)")
            if still: pr.append("after leaving and coming back every section should be folded, open: " + ", ".join(still))

        ok &= run_case(pw, "settings: leaving the tab and coming back folds everything", signed_in, c_settings_refold)

        # Home has a button for the transfers and upkeep file.
        def c_home_csv(p, pr, calls):
            p.click('#tabs button[data-v="home"]'); p.wait_for_timeout(400)
            want(pr, "button on Home", p.inner_text("#v-home"), "Download transfers and upkeep (CSV)")
            if not p.is_visible("#tcsv-go"): pr.append("the transfers button should show on Home")
            p.click("#tcsv-go"); p.wait_for_timeout(500)
            if count(calls, "GET", "/api/v1/admin/settlements.csv") != 1: pr.append("one request for the transfers file")
            want(pr, "says it is downloading", p.inner_text("#tcsv-msg"), "downloading")
            if not p.is_enabled("#tcsv-go"): pr.append("the button works again afterwards")

        ok &= run_case(pw, "Home: a button downloads the transfers and upkeep file", signed_in, c_home_csv)

        # --- late and unmatched payments: money that arrived for an order that
        # could no longer take it must be visible, explained and markable.
        def unmatched_handler(path, req, calls, state={}):
            if path == "/api/v1/unmatched-payments":
                done = "2026-11-17T09:00:00Z" if state.get("handled") else None
                return 200, [
                    {"id": "unm_1", "invoice_id": "inv_1", "order_id": "1042", "rail": "lightning", "amount_sats": 2500,
                     "reason": "invoice_expired", "detected_at": "2026-11-16T10:00:00Z", "resolved_at": done},
                    {"id": "unm_2", "invoice_id": "inv_2", "order_id": None, "rail": "ark", "amount_sats": 700,
                     "reason": "invoice_closed", "detected_at": "2026-11-15T10:00:00Z", "resolved_at": "2026-11-16T09:00:00Z"},
                    {"id": "unm_3", "invoice_id": None, "order_id": None, "source": "none", "rail": "ark", "amount_sats": 900,
                     "reason": "unknown_address", "detected_at": "2026-11-14T10:00:00Z", "resolved_at": "2026-11-14T11:00:00Z"},
                    {"id": "unm_4", "invoice_id": None, "order_id": None, "source": "none", "rail": "onchain", "amount_sats": 6000,
                     "reason": "exit_fees", "detected_at": "2026-11-13T10:00:00Z", "resolved_at": "2026-11-13T10:00:00Z"},
                ]
            if path == "/api/v1/unmatched-payments/unm_1/resolve":
                state["handled"] = True
                return 200, {"resolved": True}
            if path == "/api/v1/admin/status":
                n = 0 if state.get("handled") else 1
                return 200, {"checks": [], "counters": {"unmatched_payments_open": n}, "wallet": {}, "mode": "test", "usd_per_btc": 67000}
            return signed_in(path, req, calls)

        def c_unmatched(p, pr, calls):
            p.wait_for_timeout(300)
            want(pr, "Home counts the payment that needs the owner", p.inner_text("#attention"), "Payments that need you")
            if "1" not in p.inner_text("#alert-badge"): pr.append("the Alerts tab should show a badge of 1")
            p.click('#tabs button[data-v="alerts"]'); p.wait_for_timeout(400)
            text = p.inner_text("#unmatched")
            want(pr, "amount shown", text, "2,500 sats")
            want(pr, "rail shown", text, "Lightning")
            want(pr, "order shown", text, "order 1042")
            want(pr, "reason explained", text, "after the payment window closed")
            want(pr, "the other payment is shown as handled", text, "handled")
            want(pr, "money at an address of no order is named", text, "Money from elsewhere")
            want(pr, "and explained", text, "belongs to no invoice or order")
            want(pr, "the owner's own fee money is named", text, "Fee money for the emergency withdrawal")
            buttons = p.query_selector_all("#unmatched button:text-is(\"Mark as handled\")")
            if len(buttons) != 1: pr.append(f"only the open payment gets a Mark as handled button, saw {len(buttons)}")
            if count(calls, "POST", "/api/v1/unmatched-payments/unm_1/resolve"): pr.append("nothing may be marked handled before the click")
            p.click("#unmatched button:text-is(\"Mark as handled\")"); p.wait_for_timeout(500)
            if count(calls, "POST", "/api/v1/unmatched-payments/unm_1/resolve") != 1: pr.append("one click should mark it handled once")
            if p.query_selector_all("#unmatched button:text-is(\"Mark as handled\")"): pr.append("no button should be left once everything is handled")

        ok &= run_case(pw, "late payments: counted on Home, listed and explained in Alerts, can be marked handled", unmatched_handler, c_unmatched)
        # --- the second step: a code is only ever asked for while two-step
        # sign-in is on, so nobody without it meets a box they cannot fill in.
        def second_step_handler(twofa, paused=False, alerts="on", passkeys=False):
            def h(path, req, calls):
                if path == "/admin/session":
                    return 200, {"authenticated": True, "csrf": "tok", "password_set": True, "twofa": twofa, "paused": paused, "passkeys": passkeys}
                body = json.loads(req.post_data) if req.post_data else {}
                needs_code = path in ("/admin/keylock/save", "/admin/alerts/disable", "/admin/alerts/new-topic") or (path == "/admin/pause" and not body.get("paused"))
                if twofa and needs_code and not body.get("code"):
                    return 400, {"error": {"message": "Enter the 6-digit code from your authenticator app."}}
                if path == "/admin/pause": return 200, {"paused": body.get("paused")}
                if path in ("/admin/keylock/save", "/admin/keylock/status"):
                    return 200, {"addresses": [], "last_blocked_address": None, "last_blocked_at": None}
                if path == "/admin/alerts/status":
                    return 200, {"state": alerts, "server": "https://ntfy.sh", "default_server": "https://ntfy.sh", "topic": "ebp-faketopic123", "activity": "daily"}
                if path == "/admin/alerts/disable": return 200, {"ok": True}
                if path == "/admin/alerts/new-topic": return 200, {"ok": True}
                # The Settings card reads the passkey list too, and the page keeps "passkeys are on"
                # from the last answer, so this must agree with the session above.
                if path == "/admin/passkeys/status":
                    return 200, {"two_step_on": twofa, "passkeys": [KEY] if passkeys else [], "max": 10, "unavailable": None}
                return signed_in(path, req, calls)
            return h

        def last_body(calls, path):
            return json.loads([c for c in calls if c[1] == path][-1][2] or "{}")

        def open_folds(p):
            # The Alerts rows are drawn when the server's answer arrives. On a slow machine that is
            # after the tab opens, and drawing them again would close anything opened too early.
            if p.is_visible("#v-alerts") or p.locator("#phone-set").count():
                try: p.wait_for_selector("#phone-main, #phone-set button", state="attached", timeout=10000)
                except Exception: pass
            try: p.wait_for_load_state("networkidle", timeout=5000)
            except Exception: pass
            # A late answer can draw the rows again, closed. Open them, then check a few times that
            # they stayed open before the case clicks inside them.
            js = "document.querySelectorAll('#v-set details.fold, #v-alerts details.fold, #keylock-box').forEach(function(d){d.open=true})"
            closed = "[...document.querySelectorAll('#v-set details.fold, #v-alerts details.fold')].some(function(d){return d.offsetParent !== null && !d.open})"
            p.evaluate(js)
            for _ in range(6):
                p.wait_for_timeout(300)
                if not p.evaluate(closed): break
                p.evaluate(js)

        def c_resume_off(p, pr, calls):
            p.wait_for_timeout(500)
            if not p.is_visible("#paused-card"): pr.append("the paused banner should show on Home"); return
            if p.is_visible("#paused-card input"): pr.append("no code box while two-step sign-in is off")
            p.click('#paused-card button:text-is("Resume payments")'); p.wait_for_timeout(400)
            if p.is_visible("#paused-card"): pr.append("Resume must work without a code when two-step sign-in is off")

        def c_resume_on(p, pr, calls):
            p.wait_for_timeout(500)
            if not p.is_visible("#paused-card input"): pr.append("the code box should show while two-step sign-in is on"); return
            p.click('#paused-card button:text-is("Resume payments")'); p.wait_for_timeout(400)
            want(pr, "asked for the code, on Home where the button is", p.inner_text("#paused-card"), "6-digit code")
            if not p.is_visible("#paused-card"): pr.append("still paused after a refused Resume")
            if p.is_disabled('#paused-card button:text-is("Resume payments")'): pr.append("the button must work again after a refusal")
            p.fill("#paused-card input", "123456"); p.click('#paused-card button:text-is("Resume payments")'); p.wait_for_timeout(400)
            if p.is_visible("#paused-card"): pr.append("Resume should work with the code")
            if last_body(calls, "/admin/pause").get("code") != "123456": pr.append("the code must be sent with Resume")

        ok &= run_case(pw, "second step: Resume asks for no code without two-step sign-in", second_step_handler(False, paused=True), c_resume_off)
        ok &= run_case(pw, "second step: Resume asks for the code, on Home, with two-step sign-in", second_step_handler(True, paused=True), c_resume_on)

        def c_pause_free(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); open_folds(p); p.wait_for_timeout(300)
            if p.is_visible("#pause-card input"): pr.append("Pause is the emergency button: it must never ask for a code")
            p.click('#pause-card button:text-is("Pause new payments")'); p.wait_for_timeout(400)
            want(pr, "paused", p.inner_text("#pause-card"), "Paused")

        ok &= run_case(pw, "second step: Pause never asks for a code, even with two-step sign-in", second_step_handler(True), c_pause_free)

        def keylock_check(twofa):
            def c(p, pr, calls):
                p.click('#tabs button[data-v="hooks"]'); open_folds(p); p.wait_for_timeout(300)
                if p.is_visible("#kl-code") != twofa: pr.append(f"the shop-address code box should be {'shown' if twofa else 'hidden'}")
                p.fill("#kl-addr", "203.0.113.7"); p.click("#kl-save"); p.wait_for_timeout(400)
                if twofa:
                    want(pr, "asked for the code", p.inner_text("#kl-msg"), "6-digit code")
                    p.fill("#kl-code", "654321"); p.click("#kl-save"); p.wait_for_timeout(400)
                    if last_body(calls, "/admin/keylock/save").get("code") != "654321": pr.append("the code must be sent with the address lock")
                want(pr, "saved", p.inner_text("#kl-msg"), "Saved")
            return c

        ok &= run_case(pw, "second step: shop-address lock saves with no code box when two-step sign-in is off", second_step_handler(False), keylock_check(False))
        ok &= run_case(pw, "second step: shop-address lock asks for the code when two-step sign-in is on", second_step_handler(True), keylock_check(True))

        def phone_check(twofa):
            def c(p, pr, calls):
                p.click('#tabs button[data-v="alerts"]'); open_folds(p); p.wait_for_timeout(500)
                if p.is_visible("#phone-code") != twofa: pr.append(f"the alerts code box should be {'shown' if twofa else 'hidden'}")
                p.click('#phone-set button:text-is("Turn phone alerts off")'); p.wait_for_timeout(400)
                if twofa:
                    want(pr, "asked for the code", p.inner_text("#phone-msg"), "6-digit code")
                    if p.is_disabled('#phone-set button:text-is("Turn phone alerts off")'): pr.append("the button must work again after a refusal")
                    p.fill("#phone-code", "111222"); p.click('#phone-set button:text-is("Turn phone alerts off")'); p.wait_for_timeout(400)
                    if last_body(calls, "/admin/alerts/disable").get("code") != "111222": pr.append("the code must be sent when turning alerts off")
                elif count(calls, "POST", "/admin/alerts/disable") != 1:
                    pr.append("turning alerts off must just work without two-step sign-in")
            return c

        ok &= run_case(pw, "second step: turning alerts off needs no code without two-step sign-in", second_step_handler(False), phone_check(False))
        ok &= run_case(pw, "second step: turning working alerts off asks for the code with two-step sign-in", second_step_handler(True), phone_check(True))

        def newtopic_check(twofa, passkeys):
            def c(p, pr, calls):
                p.click('#tabs button[data-v="alerts"]'); open_folds(p); p.wait_for_timeout(500)
                p.click('#phone-newtopic button:text-is("Make a new topic name")'); p.wait_for_timeout(300)
                # Order on screen, top to bottom: password, code box, passkey button, buttons.
                ys = {}
                for name, sel in (("password", "#nt-pw"), ("code", "#nt-code"), ("passkey", "#phone-newtopic-box .pkuse button"), ("confirm", "#phone-newtopic-go")):
                    if p.locator(sel).count() and p.is_visible(sel): ys[name] = p.evaluate("s => document.querySelector(s).getBoundingClientRect().top", sel)
                want_order = ["password"] + (["code"] if twofa else []) + (["passkey"] if twofa and passkeys else []) + ["confirm"]
                if sorted(ys, key=ys.get) != want_order: pr.append(f"on screen it should read {want_order}, it reads {sorted(ys, key=ys.get)}")
                if twofa:
                    p.fill("#nt-pw", "my password"); p.click("#phone-newtopic-go"); p.wait_for_timeout(400)
                    want(pr, "asked for the code", p.inner_text("#phone-newtopic-msg"), "6-digit code")
                    if p.is_disabled("#phone-newtopic-go"): pr.append("the button must work again after a refusal")
                    p.fill("#nt-code", "333444"); p.click("#phone-newtopic-go"); p.wait_for_timeout(500)
                    b = last_body(calls, "/admin/alerts/new-topic")
                    if b.get("code") != "333444" or b.get("admin_password") != "my password": pr.append(f"the password and the code must both be sent, sent {b}")
                    if not passkeys and p.locator("#phone-newtopic-box .pkuse").count(): pr.append("no passkey button when there are no passkeys")
            return c

        ok &= run_case(pw, "second step: a new alert topic asks for the password, then the code, then offers a passkey", second_step_handler(True, passkeys=True), newtopic_check(True, True))
        ok &= run_case(pw, "second step: a new alert topic asks for the password and no code or passkey without two-step sign-in", second_step_handler(False), newtopic_check(False, False))

        # Home: a transfer whose outcome is unclear, and a payment that could not be saved.
        def unclear_handler(path, req, calls):
            if path == "/api/v1/admin/status":
                return 200, {"checks": [
                    {"id": "transfer_unknown", "level": "bad", "title": "A transfer may or may not have gone out", "detail": "Your money is safe either way. No more transfers are made until this is cleared."},
                    {"id": "payment_not_saved", "level": "bad", "title": "A payment could not be saved yet", "detail": "The money is safe in your wallet and the server tries again."},
                ], "counters": {}, "wallet": {}, "mode": "test", "usd_per_btc": 67000}
            if path == "/admin/transfer-outcome" and req.method == "POST":
                return 200, {"ok": True}
            return signed_in(path, req, calls)

        def c_unclear(p, pr, calls):
            home = p.inner_text("#health")
            want(pr, "unclear transfer line", home, "may or may not have gone out")
            want(pr, "unsaved payment line", home, "could not be saved yet")
            if p.locator("#health button").count() != 2:
                pr.append("only the unclear transfer gets buttons (It arrived / It did not arrive)")
            # Not confirming does nothing.
            p.click('#health button:text-is("It did not arrive")'); p.wait_for_timeout(200)
            p.click('#dlg-back button:text-is("Not yet")'); p.wait_for_timeout(200)
            if count(calls, "POST", "/admin/transfer-outcome") != 0:
                pr.append("nothing may be sent to the server until the answer is confirmed")
            p.click('#health button:text-is("It arrived")'); p.wait_for_timeout(200)
            p.click('#dlg-back button:text-is("Yes")'); p.wait_for_timeout(400)
            if count(calls, "POST", "/admin/transfer-outcome") != 1:
                pr.append("confirming must send the answer once")
            else:
                body = json.loads([c for c in calls if c[1] == "/admin/transfer-outcome"][0][2] or "{}")
                if body.get("outcome") != "arrived": pr.append(f"wrong answer sent: {body}")

        ok &= run_case(pw, "Home: an unclear transfer and an unsaved payment are plain red lines; the two buttons ask first and send the answer once",
                       unclear_handler, c_unclear)

        # Home: the WooCommerce plugin is older than the server -> a yellow line with the steps.
        def plugin_handler(path, req, calls):
            if path == "/api/v1/admin/status":
                return 200, {"checks": [
                    {"id": "wallet", "level": "ok", "title": "Wallet is connected", "detail": ""},
                    {"id": "plugin", "level": "warn", "title": "Your WooCommerce plugin is older than your payment server",
                     "detail": "Your shop has version 0.3.3-rc6 of the plugin and this server is 0.3.4-rc1. Payments keep working.",
                     "steps": ["On your payment server (this page): download ebp-bitcoin-woocommerce.zip from https://github.com/reya01/easy_bitcoin_payments/releases and open the top release.",
                               "On your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose that file and press Install Now.",
                               "When WordPress says the plugin is already installed, choose Replace current with uploaded."]},
                ], "counters": {}, "wallet": {}, "mode": "test", "usd_per_btc": 67000}
            return signed_in(path, req, calls)

        def c_plugin(p, pr, calls):
            home = p.inner_text("#health")
            want(pr, "plugin line", home, "older than your payment server")
            want(pr, "steps", home, "Replace current with uploaded")
            if "1 thing needs a look" not in home: pr.append("the plugin line counts as one thing to look at")
            items = p.locator("#health ol.check-steps li").count()
            if items != 3: pr.append(f"the steps must be a numbered list of 3: {items}")
            links = p.locator("#health ol.check-steps a")
            if links.count() != 1: pr.append(f"the releases address must be a link: {links.count()}")
            else:
                href = links.first.get_attribute("href")
                if href != "https://github.com/reya01/easy_bitcoin_payments/releases": pr.append(f"wrong link: {href}")
                if links.first.get_attribute("rel") != "noopener noreferrer" or links.first.get_attribute("target") != "_blank":
                    pr.append("the link must open in a new tab without the opener")
            if p.locator("#health .check-ok ol").count(): pr.append("a green line shows no steps")

        ok &= run_case(pw, "Home: an older WooCommerce plugin is a yellow line with numbered steps and a link to the releases",
                       plugin_handler, c_plugin)
    sys.exit(0 if ok else 1)


main()
