#!/usr/bin/env python3
"""The Home tab's Update card and Version row, with the server mocked.

Checks the update helper flow: two decisions (Start update, then Update now),
the Now/New comparison and signature line, links to inspect further on GitHub,
password plus code for the second decision, a clear reason when refused, the
install line when the helper is missing, and the reload after Done.
Run: python3 tests/e2e/update_card.py [screenshot-dir]
"""
import json, os, sys, time
from playwright.sync_api import sync_playwright
from page_assets import HEADERS, serve_asset, watch_csp

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
HTML = open(os.path.join(ROOT, "assets", "dashboard.html")).read()
ORIGIN = "http://ebp.test"
SHOTS = sys.argv[1] if len(sys.argv) > 1 else ""
CUR, NEW = "0.2.1-rc2", "0.2.2-rc1"
DIGEST = "sha256:" + "c" * 64
COMMIT = "d" * 40
RUN = "https://github.com/reya01/easy_bitcoin_payments/actions/runs/123/attempts/1"
LATEST = {"version": NEW, "url": "https://github.com/reya01/easy_bitcoin_payments/releases/tag/v" + NEW, "security": False, "prerelease": True}


def version(helper=1, status=None, current=CUR, available=True):
    return {"current": current, "check_enabled": True, "latest": LATEST if available else None,
            "update_available": available, "open_orders": 0, "host": "docker",
            "helper_version": helper, "helper_status": status,
            "repo_url": "https://github.com/reya01/easy_bitcoin_payments"}


def ready(req="ab" * 8):
    return {"state": "ready", "code": "ok", "request_id": req, "running": CUR, "version": NEW,
            "digest": DIGEST, "commit": COMMIT, "run_url": RUN, "at": 1}


def run_case(pw, name, handler_for, checks, twofa=False, shot=""):
    b = pw.chromium.launch()
    p = b.new_context(viewport={"width": 390, "height": 1400}).new_page()
    errs, calls = [], []
    p.on("pageerror", lambda e: errs.append(str(e)))
    watch_csp(p, errs)

    def handler(route):
        req = route.request
        path = req.url[len(ORIGIN):].split("?")[0]
        if path in ("/admin", "/admin/"):
            return route.fulfill(status=200, content_type="text/html", body=HTML, headers=HEADERS)
        if serve_asset(route, path):
            return
        calls.append((req.method, path, req.post_data))
        if path == "/admin/session":
            return route.fulfill(status=200, content_type="application/json", body=json.dumps(
                {"authenticated": True, "csrf": "tok", "password_set": True, "twofa": twofa}))
        if path == "/api/v1/admin/status":
            return route.fulfill(status=200, content_type="application/json", body=json.dumps(
                {"checks": [], "counters": {}, "wallet": {}, "mode": "live", "usd_per_btc": 67000}))
        out = handler_for(path, req, calls)
        if out is None:
            return route.fulfill(status=200, content_type="application/json", body="{}")
        return route.fulfill(status=out[0], content_type="application/json", body=json.dumps(out[1]))

    p.route(ORIGIN + "/**", handler)
    p.goto(ORIGIN + "/admin")
    p.wait_for_timeout(600)
    problems = []
    try:
        checks(p, problems, calls)
    except Exception as e:  # noqa: BLE001
        problems.append(f"check crashed: {e}")
    if SHOTS and shot:
        p.locator("#update").screenshot(path=os.path.join(SHOTS, shot + ".png"))
    if errs:
        problems.append(f"script errors: {errs}")
    b.close()
    print(("FAIL  " if problems else "PASS  ") + name + ("  -> " + "; ".join(problems) if problems else ""))
    return not problems


def want(pr, what, got, text):
    if text.lower() not in (got or "").lower():
        pr.append(f"{what}: wanted '{text}', saw '{(got or '')[:160]}'")


def body_of(calls, path):
    sent = [c for c in calls if c[0] == "POST" and c[1] == path]
    return json.loads(sent[-1][2]) if sent else None


def main():
    ok = True
    with sync_playwright() as pw:
        # 1. Helper missing: the install line, and today's two commands as the fallback.
        def missing(path, req, calls):
            return (200, version(helper=None)) if path == "/api/v1/admin/version" else None

        def c_missing(p, pr, calls):
            if p.locator("#update details.updfold").count() != 1: pr.append("the Console steps should be one folded option")
            elif p.evaluate("document.querySelector('#update details.updfold').open"): pr.append("the Console steps must start folded")
            if "update.sh" in p.inner_text("#update"): pr.append("folded commands should not show until opened")
            want(pr, "fallback label", p.inner_text("#update details.updfold > summary"), "Did the automatic update fail?")
            p.click("#update details.updfold > summary"); p.wait_for_timeout(200)
            t = p.inner_text("#update")
            want(pr, "move to the folder first", t, "cd /opt/ebp")
            want(pr, "install line", t, "./scripts/install-update-helper.sh")
            want(pr, "refresh after installing", t, "refresh this admin page")
            want(pr, "fallback", t, "./scripts/update.sh --check " + NEW)
            if p.locator('#update button:text-is("Start update")').count(): pr.append("no Start update without the helper")
            want(pr, "version row", p.inner_text("#version-row"), "Update available")
        ok &= run_case(pw, "helper missing: install line and Console fallback", missing, c_missing, shot="update-missing")

        # 2. Up to date: the Version row says so and the card stays hidden.
        def uptodate(path, req, calls):
            return (200, version(available=False)) if path == "/api/v1/admin/version" else None

        def c_uptodate(p, pr, calls):
            want(pr, "version row", p.inner_text("#version-row"), CUR + " · up to date")
            if p.is_visible("#update"): pr.append("card should be hidden when up to date")
        ok &= run_case(pw, "up to date: Version row says so, no card", uptodate, c_uptodate)

        # 3. First decision, then the comparison, then the second decision with password and code.
        state = {"checked": False}

        def flow(path, req, calls):
            if path == "/admin/update/check":
                state["checked"] = True
                return 200, {"request_id": "ab" * 8}
            if path == "/admin/update/apply":
                return 200, {"request_id": "cd" * 8}
            if path == "/api/v1/admin/version":
                return 200, version(status=ready() if state["checked"] else None)
            return None

        def c_flow(p, pr, calls):
            want(pr, "offer", p.inner_text("#update"), "Update available: version " + NEW)
            if body_of(calls, "/admin/update/check"): pr.append("nothing may be checked before Start update")
            p.click('#update button:text-is("Start update")')
            p.wait_for_timeout(300)
            if (body_of(calls, "/admin/update/check") or {}).get("version") != NEW: pr.append("Start update must ask to check the new version")
            want(pr, "checking", p.inner_text("#update"), "Checking version " + NEW)
            p.wait_for_timeout(3600)
            t = p.inner_text("#update")
            for words in ["Now", CUR, "New", NEW, "Signature OK", "release workflow for v" + NEW, COMMIT[:12], DIGEST, "Inspect it further on GitHub"]:
                want(pr, "comparison", t, words)
            hrefs = p.eval_on_selector_all("#update a", "as => as.map(a => a.href)")
            if LATEST["url"] not in hrefs: pr.append("release page link missing")
            if RUN not in hrefs: pr.append("workflow run link missing")
            if body_of(calls, "/admin/update/apply"): pr.append("nothing may be applied before Update now")
            t = p.inner_text("#update")
            for words in ["Before you update: two quick checks", "1. Download a fresh backup", "Go to Download a backup", "Save the file somewhere that is not this server", "2. Check your 12 recovery words", "never stores or shows your 12 recovery words", "Tick both boxes"]:
                want(pr, "before-you-update box", t, words)
            # Update now stays off until BOTH boxes are ticked, and nothing is sent meanwhile.
            btn = '#update button:text-is("Update now")'
            if not p.is_disabled(btn): pr.append("Update now must start switched off")
            p.fill("#upd-pw", "my admin password"); p.fill("#upd-code", "123456")
            p.check("#upd-ack-backup"); p.wait_for_timeout(100)
            if not p.is_disabled(btn): pr.append("backup box alone must not turn Update now on")
            p.uncheck("#upd-ack-backup"); p.check("#upd-ack-seed"); p.wait_for_timeout(100)
            if not p.is_disabled(btn): pr.append("recovery-words box alone must not turn Update now on")
            if body_of(calls, "/admin/update/apply"): pr.append("nothing may be applied with a box unticked")
            p.check("#upd-ack-backup"); p.wait_for_timeout(100)
            if p.is_disabled(btn): pr.append("both boxes ticked must turn Update now on")
            p.click(btn)
            p.wait_for_timeout(300)
            b = body_of(calls, "/admin/update/apply") or {}
            if b.get("backup_ack") is not True or b.get("seed_ack") is not True: pr.append(f"apply must send both promises, sent {b}")
            if b.get("digest") != DIGEST or b.get("version") != NEW: pr.append(f"apply must send the shown digest and version, sent {b}")
            if b.get("password") != "my admin password" or b.get("code") != "123456": pr.append("apply must send the password and the code")
            want(pr, "updating", p.inner_text("#update"), "Updating to version " + NEW)
        ok &= run_case(pw, "two decisions: check, compare, then password and code", flow, c_flow, twofa=True, shot="update-confirm-step")

        # 3b. The confirm screen as it looks (for the screenshot), without two-step sign-in: no code box.
        def at_ready(path, req, calls):
            return (200, version(status=ready())) if path == "/api/v1/admin/version" else None

        def c_ready(p, pr, calls):
            if p.is_visible("#upd-code"): pr.append("no code box without two-step sign-in")
            if not p.is_visible("#upd-pw"): pr.append("the password is always asked")
        ok &= run_case(pw, "confirm screen: password always, code only with two-step sign-in", at_ready, c_ready, shot="update-confirm")

        # 4. A wrong password is shown and the button works again.
        def wrong_pw(path, req, calls):
            if path == "/admin/update/apply":
                return 400, {"error": {"message": "That is not your admin password."}}
            return (200, version(status=ready())) if path == "/api/v1/admin/version" else None

        def c_wrong(p, pr, calls):
            p.fill("#upd-pw", "nope"); p.check("#upd-ack-backup"); p.check("#upd-ack-seed"); p.click('#update button:text-is("Update now")'); p.wait_for_timeout(300)
            want(pr, "message", p.inner_text("#update"), "not your admin password")
            if p.is_disabled('#update button:text-is("Update now")'): pr.append("button must work again after a refusal")
        ok &= run_case(pw, "wrong password: clear message, try again", wrong_pw, c_wrong)

        # 5. Refused checks give one clear reason each.
        for code, words in [("older", "older than the one you run"), ("signature_failed", "signature check failed"),
                            ("digest_changed", "changed since you checked"), ("no_digest", "Could not download")]:
            st = {"state": "refused", "code": code, "request_id": "ab" * 8, "running": CUR, "version": NEW,
                  "digest": "", "commit": "", "run_url": "", "at": 1}

            def refused(path, req, calls, st=st):
                return (200, version(status=st)) if path == "/api/v1/admin/version" else None

            def c_ref(p, pr, calls, words=words):
                t = p.inner_text("#update")
                want(pr, "reason", t, words)
                want(pr, "nothing changed", t, "Nothing was changed")
                if p.is_visible("#upd-pw"): pr.append("no password box after a refusal")
            ok &= run_case(pw, f"refused ({code}): one clear reason", refused, c_ref, shot="update-refused" if code == "signature_failed" else "")

        # 6. Done: after the restart the new version answers, the card says so and the page reloads.
        stage = {"n": 0}

        def done(path, req, calls):
            if path == "/admin/update/apply":
                return 200, {"request_id": "cd" * 8}
            if path == "/api/v1/admin/version":
                stage["n"] += 1
                if any(c[1] == "/admin/update/apply" for c in calls) and stage["n"] > 3:
                    return 200, version(current=NEW, available=False, status=dict(ready(), state="done", running=NEW, version=NEW, at=int(time.time())))
                return 200, version(status=ready())
            return None

        def c_done(p, pr, calls):
            p.fill("#upd-pw", "pw"); p.check("#upd-ack-backup"); p.check("#upd-ack-seed"); p.click('#update button:text-is("Update now")')
            p.wait_for_timeout(14000)
            want(pr, "done", p.inner_text("body"), "Updated to version " + NEW)
            loads = len([c for c in calls if c[1] == "/admin/session"])
            if loads < 2: pr.append("the page should reload itself after Done")
        ok &= run_case(pw, "done: says so, then reloads the page", done, c_done)

        # 7. Settings, Security activity: an update line says which version and digest it was
        # about; other lines (a failed sign-in with a detail) do not show their detail.
        def activity(path, req, calls):
            if path == "/api/v1/audit-log":
                return 200, [
                    {"id": "3", "action": "admin.update_approved", "created_at": "2026-11-29T14:00:00Z",
                     "detail": f"approved the update to {NEW} ({DIGEST}); confirmed a fresh backup and the 12 recovery words"},
                    {"id": "2", "action": "admin.update_checked", "created_at": "2026-11-29T13:59:00Z",
                     "detail": f"asked the update helper to check version {NEW}"},
                    {"id": "1", "action": "admin.login_failed", "created_at": "2026-11-29T13:00:00Z",
                     "detail": "from 203.0.113.9"},
                ]
            return None

        def c_activity(p, pr, calls):
            p.click('#tabs button[data-v="set"]'); p.wait_for_timeout(500)
            p.evaluate("document.getElementById('fold-audit').open = true"); p.wait_for_timeout(200)
            t = p.inner_text("#audit")
            want(pr, "approved line", t, "admin update approved")
            want(pr, "approved version", t, "approved the update to " + NEW)
            want(pr, "approved digest", t, DIGEST)
            want(pr, "checked version", t, "check version " + NEW)
            if "203.0.113.9" in t: pr.append("a sign-in line must not show its detail")
        ok &= run_case(pw, "security activity: update lines name the version and digest", activity, c_activity)

        # The running-release check under the Version row (helper version 2 and newer).
        def vst(state, code="ok", version=CUR, at=None):
            return {"state": state, "code": code, "request_id": "ab" * 8, "running": version, "version": version,
                    "digest": "sha256:" + "e" * 64, "commit": COMMIT, "run_url": "", "at": at or int(time.time())}
        def verify_flow():
            st = {"n": 0}
            def h(path, req, calls):
                if path == "/admin/update/verify":
                    st["n"] = 1; return 200, {"request_id": "ab" * 8}
                if path == "/api/v1/admin/version":
                    v = version(helper=2, available=False); v["helper_can_verify"] = True
                    if st["n"] == 1: v["verify_status"] = vst("checking"); st["n"] = 2
                    elif st["n"] >= 2: v["verify_status"] = vst("verified")
                    return 200, v
                return None
            return h
        def c_verify(p, pr, calls):
            if not p.is_visible("#verify-start"): pr.append("a button to check the running release"); return
            want(pr, "button", p.inner_text("#verify-start"), "Check that this server runs the real release")
            p.click("#verify-start"); p.wait_for_timeout(500)
            if not [c for c in calls if c[1] == "/admin/update/verify"]: pr.append("the button asks the helper")
            want(pr, "while it checks", p.inner_text("#verify-line"), "Checking that this server runs its signed release")
            p.wait_for_timeout(7000)
            t = p.inner_text("#verify-line")
            want(pr, "the answer", t, "Runs exactly the signed " + CUR + " release")
            want(pr, "which image", t, "sha256:eeeeeeee")
            want(pr, "honest about what it shows", t, "not that it has no bugs")
        ok &= run_case(pw, "verify: the running release is checked on request and confirmed", verify_flow(), c_verify)
        def answer(status, helper=2):
            def h(path, req, calls):
                if path == "/api/v1/admin/version":
                    v = version(helper=helper, available=False); v["helper_can_verify"] = helper >= 2; v["verify_status"] = status
                    return 200, v
                return None
            return h
        def c_mismatch(p, pr, calls):
            t = p.inner_text("#verify-line") if p.is_visible("#verify-line") else ""
            want(pr, "a red line", t, "This server is NOT running the signed " + CUR + " release")
            want(pr, "what to do", t, "Pause new payments")
            if not p.locator("#verify-line .bad").count(): pr.append("shown as a problem (red)")
        ok &= run_case(pw, "verify: a different running image is a red line with what to do", answer(vst("refused", "running_mismatch")), c_mismatch)
        def c_local(p, pr, calls):
            want(pr, "said plainly, not called wrong", p.inner_text("#verify-line"), "built on this computer")
            if p.locator("#verify-line .bad").count(): pr.append("a local build is not a red line")
        ok &= run_case(pw, "verify: a server built on its own computer is said plainly", answer(vst("refused", "built_locally")), c_local)
        def c_stale(p, pr, calls):
            t = p.inner_text("#verify-line") if p.is_visible("#verify-line") else ""
            if "Runs exactly" in t: pr.append("an answer about an older version is not shown as today's")
            want(pr, "offers a fresh check", t, "Check that this server runs the real release")
        ok &= run_case(pw, "verify: an answer from before the last update is not shown", answer(vst("verified", version="0.2.0")), c_stale)
        def c_stuck(p, pr, calls):
            want(pr, "a check that never finished says so", p.inner_text("#verify-line"), "The check could not finish")
        ok &= run_case(pw, "verify: a check left unfinished long ago says so", answer(vst("checking", at=int(time.time()) - 3600)), c_stuck)
        def c_old_helper(p, pr, calls):
            if p.locator("#verify-line").count(): pr.append("an older helper cannot check, so no button")
        ok &= run_case(pw, "verify: an older helper offers no check", answer(None, helper=1), c_old_helper)
    sys.exit(0 if ok else 1)


main()
