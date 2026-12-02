#!/usr/bin/env python3
"""Load test: hundreds of payments at once through the real EBP binary and the fake wallet.

A shop's worth of checkouts is made at the same time (300 invoices, 32 at a time), every
one is paid in a burst, and the server must end up with exactly one payment on each invoice,
every invoice paid for exactly its amount, no payment left unmatched, and every request it
made to the wallet matching the pinned OpenAPI spec. Also checks the whole thing finishes in a
sensible time, so a slow database query or lock shows up here and not on a busy shop.

Usage: load_payments.py <path-to-ebp-binary>
"""
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
EBP_BIN = os.path.abspath(sys.argv[1])
FAKE_PORT, EBP_PORT = 18991, 18980
TOKEN = "load-token"
N = int(os.environ.get("EBP_LOAD_PAYMENTS", "300"))
LIMIT_SECS = 150
tmp = tempfile.mkdtemp(prefix="ebp-load-")
procs, results = [], []


def http(method, url, body=None, headers=None, timeout=30):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method, headers={"content-type": "application/json", **(headers or {})})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read()
            return r.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw)
        except Exception:  # noqa: BLE001
            return e.code, raw.decode(errors="replace")


def wait_for(fn, what, timeout=60, every=0.5):
    end, last = time.time() + timeout, None
    while time.time() < end:
        try:
            last = fn()
            if last:
                return last
        except Exception as e:  # noqa: BLE001
            last = e
        time.sleep(every)
    raise AssertionError(f"timed out waiting for: {what} (last: {last})")


def step(name, fn):
    t0 = time.time()
    try:
        fn()
        results.append((name, True))
        print(f"PASS  {name}  ({time.time() - t0:.1f}s)", flush=True)
    except Exception as e:  # noqa: BLE001
        results.append((name, False))
        print(f"FAIL  {name}: {repr(e)[:900]}", flush=True)


def main():
    data = os.path.join(tmp, "data")
    os.makedirs(data)
    f = open(os.path.join(tmp, "fake.log"), "w")
    procs.append(subprocess.Popen([sys.executable, os.path.join(HERE, "fake_barkd.py"), str(FAKE_PORT), TOKEN],
                                  stdout=f, stderr=subprocess.STDOUT, cwd=tmp))
    wait_for(lambda: http("GET", f"http://127.0.0.1:{FAKE_PORT}/ping")[0] == 200, "fake barkd")
    http("POST", f"http://127.0.0.1:{FAKE_PORT}/api/v1/wallet/create", {"network": "signet"})
    env = {
        "PATH": os.environ["PATH"],
        "EBP_BIND_ADDR": f"127.0.0.1:{EBP_PORT}",
        "EBP_PUBLIC_BASE_URL": f"http://127.0.0.1:{EBP_PORT}",
        "EBP_DATABASE_PATH": os.path.join(data, "ebp.sqlite3"),
        "EBP_BARKD_URL": f"http://127.0.0.1:{FAKE_PORT}/api/v1",
        "EBP_BARKD_TOKEN": TOKEN,
        "EBP_WATCHER_INTERVAL_SECS": "1",
        "EBP_SETTLEMENT_INTERVAL_SECS": "3600",
        "EBP_INVOICE_RATE_LIMIT_PER_MIN": "0",
        "EBP_UPDATE_CHECK": "false",
    }
    f = open(os.path.join(tmp, "ebp.log"), "w")
    procs.append(subprocess.Popen([EBP_BIN, "serve"], stdout=f, stderr=subprocess.STDOUT, env=env, cwd=tmp))
    wait_for(lambda: http("GET", f"http://127.0.0.1:{EBP_PORT}/api/v1/health")[0] in (200, 503), "EBP")
    db = sqlite3.connect(os.path.join(data, "ebp.sqlite3"), timeout=30)
    db.execute("INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES ('setup_complete','true',strftime('%s','now'))")
    db.commit()
    db.close()
    out = subprocess.run([EBP_BIN, "store", "create", "--name", "Load Shop"], capture_output=True, text=True, env=env, cwd=tmp)
    assert out.returncode == 0, out.stderr
    api_key = re.search(r"(ebp_[A-Za-z0-9_\-]+)", out.stdout).group(1)
    base = f"http://127.0.0.1:{EBP_PORT}"
    auth = {"authorization": f"Bearer {api_key}"}
    invoices = []

    def make_all():
        def one(i):
            code, inv = http("POST", f"{base}/api/v1/invoices", {"order_id": f"load-{i}", "sats": 1000 + i}, auth)
            assert code in (200, 201), (i, code, str(inv)[:300])
            return inv

        with ThreadPoolExecutor(max_workers=32) as pool:
            invoices.extend(pool.map(one, range(N)))
        assert len({i["id"] for i in invoices}) == N, "every invoice has its own id"
        assert len({i["ark_address"] for i in invoices}) == N, "every invoice has its own address"

    step(f"{N} checkouts made at the same time, each with its own address", make_all)

    t_paid = [0.0]

    def pay_all():
        t0 = time.time()
        for inv in invoices:
            http("POST", f"http://127.0.0.1:{FAKE_PORT}/__ctl", {"action": "pay_ark", "address": inv["ark_address"], "sats": inv["amount_sats"]})
        want = sum(i["amount_sats"] for i in invoices)

        def credited():
            c = sqlite3.connect(os.path.join(data, "ebp.sqlite3"), timeout=30)
            try:
                n, s = c.execute("SELECT COUNT(*), COALESCE(SUM(paid_sats),0) FROM invoices WHERE status = 'paid'").fetchone()
            finally:
                c.close()
            return (n, s) if (n, s) == (N, want) else False

        wait_for(credited, f"all {N} invoices paid for exactly their amounts", timeout=LIMIT_SECS)
        t_paid[0] = time.time() - t0
        print(f"      {N} payments credited in {t_paid[0]:.1f}s", flush=True)

    step(f"{N} payments arrive in a burst and every invoice ends up paid for exactly its amount", pay_all)

    def counted_once():
        c = sqlite3.connect(os.path.join(data, "ebp.sqlite3"), timeout=30)
        try:
            n_pay = c.execute("SELECT COUNT(*) FROM payments").fetchone()[0]
            twice = c.execute("SELECT COUNT(*) FROM (SELECT invoice_id FROM payments GROUP BY invoice_id HAVING COUNT(*) > 1)").fetchone()[0]
            coins = c.execute("SELECT COUNT(DISTINCT vtxo_id) FROM payments WHERE vtxo_id IS NOT NULL").fetchone()[0]
            lost = c.execute("SELECT COUNT(*) FROM unmatched_payments").fetchone()[0]
            wrong = c.execute("SELECT COUNT(*) FROM invoices i WHERE i.paid_sats <> (SELECT COALESCE(SUM(amount_sats),0) FROM payments p WHERE p.invoice_id = i.id)").fetchone()[0]
        finally:
            c.close()
        assert n_pay == N, f"one payment per invoice: {n_pay} payments for {N} invoices"
        assert twice == 0, f"{twice} invoices have more than one payment"
        assert coins == N, f"every coin counted once: {coins} coins for {N} payments"
        assert lost == 0, f"{lost} payments left unmatched"
        assert wrong == 0, f"{wrong} invoices whose paid amount differs from the sum of their payments"

    step("each payment is counted once, to its own invoice, and nothing is left unmatched", counted_once)

    def quick_enough():
        assert t_paid[0] < LIMIT_SECS, t_paid[0]
        # Every invoice answers quickly while the server is under no load again.
        t0 = time.time()
        for inv in invoices[:50]:
            code, got = http("GET", f"{base}/api/v1/invoices/{inv['id']}", headers=auth)
            assert code == 200 and got["status"] == "paid", (code, got)
        assert time.time() - t0 < 30, "50 invoice reads should take seconds"

    step("invoices still answer quickly afterwards", quick_enough)

    def wallet_calls_valid():
        v = http("GET", f"http://127.0.0.1:{FAKE_PORT}/__ctl/violations")[1]
        assert v == [], v

    step("every request EBP made to the wallet matched the pinned OpenAPI spec", wallet_calls_valid)


try:
    main()
except Exception as e:  # noqa: BLE001
    print(f"FAIL  setup: {e!r}"[:1500], flush=True)
    results.append(("setup", False))
finally:
    for p in procs:
        p.terminate()
    if any(not ok for _, ok in results):
        for n in ("ebp", "fake"):
            p = os.path.join(tmp, f"{n}.log")
            if os.path.exists(p):
                print(f"--- {n}.log (tail)\n" + open(p).read()[-2500:])
    shutil.rmtree(tmp, ignore_errors=True)

failed = [n for n, ok in results if not ok]
print(f"\n{len(results) - len(failed)}/{len(results)} steps passed")
sys.exit(1 if failed else 0)
