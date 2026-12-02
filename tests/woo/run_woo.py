#!/usr/bin/env python3
"""WooCommerce end-to-end: real EBP binary + fake barkd + a real WordPress with
WooCommerce (docker) running our plugin.

Flow: a customer checks out through the WooCommerce Store API (the same server
path the block checkout uses), is sent to the EBP checkout page, "pays" through
the fake wallet, and the order must flip to paid by itself via the signed
webhook. Also checks bad/forged webhooks, a partial payment, and that the block
checkout script is registered.

Usage: run_woo.py <path-to-ebp-binary>      (needs docker and python3)
"""
import hashlib
import hmac
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from http.cookiejar import CookieJar
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
PLUGIN_DIR = os.environ.get("EBP_PLUGIN_DIR") or os.path.join(ROOT, "integrations", "woocommerce", "ebp-bitcoin")
sys.path.insert(0, os.path.join(ROOT, "tests", "e2e"))
EBP_BIN = os.path.abspath(sys.argv[1])
FAKE_PORT, EBP_PORT, WP_PORT = 18891, 18880, 18885
TOKEN = "woo-token"
NET = "woonet"
WP_IMAGE = os.environ.get("EBP_WOO_WP_IMAGE") or "wordpress:latest"
WC_VERSION = os.environ.get("EBP_WOO_WC_VERSION") or ""
if WC_VERSION == "latest":
    WC_VERSION = ""
tmp = tempfile.mkdtemp(prefix="ebp-woo-")
procs, results = [], []


def sh(*argv, check=True, capture=True):
    r = subprocess.run(argv, capture_output=capture, text=True)
    if check and r.returncode != 0:
        raise RuntimeError(f"{' '.join(argv)[:200]} -> {r.returncode}\n{r.stdout[-800:]}\n{r.stderr[-800:]}")
    return r.stdout.strip()


def http(method, url, body=None, headers=None, raw=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    h = {"content-type": "application/json", **(headers or {})}
    req = urllib.request.Request(url, data=data, method=method, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            b = r.read()
            return r.status, dict(r.headers), b
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read()


def jhttp(*a, **k):
    code, hdr, b = http(*a, **k)
    try:
        return code, hdr, json.loads(b)
    except Exception:
        return code, hdr, b.decode(errors="replace")


def wait_for(fn, what, timeout=60, every=1):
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


def step(name):
    def deco(fn):
        t0 = time.time()
        try:
            fn()
            results.append((name, True))
            print(f"PASS  {name}  ({time.time() - t0:.1f}s)", flush=True)
        except Exception as e:  # noqa: BLE001
            results.append((name, False))
            print(f"FAIL  {name}: {repr(e)[:900]}", flush=True)
        return fn

    return deco


def diag(label, body):
    """When a checkout page is not what we expect, say what it is (shown in the CI log)."""
    html = body.decode(errors="replace") if isinstance(body, bytes) else body
    title = re.search(r"<title>(.*?)</title>", html, re.S)
    text = re.sub(r"\s+", " ", re.sub(r"<(script|style)[^>]*>.*?</\1>", " ", html, flags=re.S))
    text = re.sub(r"<[^>]+>", " ", text)
    text = re.sub(r"\s+", " ", text)
    print(f"      DIAG {label}: {len(html)} bytes; title={title.group(1).strip() if title else None!r}; "
          f"payment_method={html.count('payment_method')}; ebp={html.count('ebp')}; "
          f"wc-block-checkout={html.count('wc-block-checkout')}; woocommerce-checkout={html.count('woocommerce-checkout')}; "
          f"text[:500]={text.strip()[:500]!r}", flush=True)


def wpcli(*args):
    return sh("docker", "run", "--rm", "--network", NET, "--add-host=host.docker.internal:host-gateway", "--volumes-from", "woo-wp", "--user", "33:33",
              "-e", "WORDPRESS_DB_HOST=woo-db", "-e", "WORDPRESS_DB_USER=wp", "-e", "WORDPRESS_DB_PASSWORD=wp",
              "-e", "WORDPRESS_DB_NAME=wp", "wordpress:cli", "wp", *args)


def fake(**kw):
    return jhttp("POST", f"http://127.0.0.1:{FAKE_PORT}/__ctl", kw)[2]


def cleanup():
    for p in procs:
        p.terminate()
    sh("docker", "rm", "-f", "woo-wp", "woo-db", check=False)
    sh("docker", "network", "rm", NET, check=False)


def main():
    data = os.path.join(tmp, "data")
    os.makedirs(data)
    sh("docker", "network", "create", NET)
    sh("docker", "run", "-d", "--name", "woo-db", "--network", NET, "-e", "MARIADB_ROOT_PASSWORD=root",
       "-e", "MARIADB_DATABASE=wp", "-e", "MARIADB_USER=wp", "-e", "MARIADB_PASSWORD=wp", "mariadb:11")
    sh("docker", "run", "-d", "--name", "woo-wp", "--network", NET, "--add-host=host.docker.internal:host-gateway",
       "-p", f"127.0.0.1:{WP_PORT}:80",
       "-e", "WORDPRESS_DB_HOST=woo-db", "-e", "WORDPRESS_DB_USER=wp", "-e", "WORDPRESS_DB_PASSWORD=wp",
       "-e", "WORDPRESS_DB_NAME=wp",
       "-v", f"{PLUGIN_DIR}:/var/www/html/wp-content/plugins/ebp-bitcoin:ro",
       WP_IMAGE)

    for name, argv in (
        ("fake", [sys.executable, os.path.join(ROOT, "tests", "e2e", "fake_barkd.py"), str(FAKE_PORT), TOKEN]),
    ):
        f = open(os.path.join(tmp, f"{name}.log"), "w")
        procs.append(subprocess.Popen(argv, stdout=f, stderr=subprocess.STDOUT, cwd=tmp))
    wait_for(lambda: http("GET", f"http://127.0.0.1:{FAKE_PORT}/ping")[0] == 200, "fake barkd")

    # The wallet the wizard would have created.
    http("POST", f"http://127.0.0.1:{FAKE_PORT}/api/v1/wallet/create", {"mnemonic": None})
    env = {
        "PATH": os.environ["PATH"],
        "EBP_BIND_ADDR": f"0.0.0.0:{EBP_PORT}",
        "EBP_PUBLIC_BASE_URL": f"http://127.0.0.1:{EBP_PORT}",
        "EBP_DATABASE_PATH": os.path.join(data, "ebp.sqlite3"),
        "EBP_BARKD_URL": f"http://127.0.0.1:{FAKE_PORT}/api/v1",
        "EBP_BARKD_TOKEN": TOKEN,
        "EBP_WATCHER_INTERVAL_SECS": "1",
        "EBP_SETTLEMENT_INTERVAL_SECS": "3600",
        "EBP_WEBHOOK_ALLOW_PRIVATE": "1",
        "EBP_UPDATE_CHECK": "false",
    }
    f = open(os.path.join(tmp, "ebp.log"), "w")
    procs.append(subprocess.Popen([EBP_BIN, "serve"], stdout=f, stderr=subprocess.STDOUT, env=env, cwd=tmp))
    wait_for(lambda: http("GET", f"http://127.0.0.1:{EBP_PORT}/api/v1/health")[0] in (200, 503), "EBP")
    # Mark setup complete (the wizard itself is covered by the browser e2e).
    db = sqlite3.connect(os.path.join(data, "ebp.sqlite3"))
    db.execute("INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES ('setup_complete','true',strftime('%s','now'))")
    db.commit()
    db.close()
    out = subprocess.run([EBP_BIN, "store", "create", "--name", "Woo Shop", "--webhook-url",
                          f"http://127.0.0.1:{WP_PORT}/?wc-api=ebp_bitcoin"],
                         capture_output=True, text=True, env=env, cwd=tmp)
    assert out.returncode == 0, out.stderr
    api_key = re.search(r"(ebp_[A-Za-z0-9_\-]+)", out.stdout).group(1)
    secret = re.search(r"signing secret.*\n\s+(\S+)", out.stdout).group(1)
    base = f"http://127.0.0.1:{EBP_PORT}"
    wp = f"http://127.0.0.1:{WP_PORT}"

    # ---------------------------------------------------------- install WP
    wait_for(lambda: http("GET", f"{wp}/")[0] in (200, 302, 500), "wordpress container", timeout=120)
    wait_for(lambda: "Connected" in subprocess.run(
        ["docker", "exec", "woo-db", "mariadb-admin", "-uwp", "-pwp", "ping"], capture_output=True, text=True).stdout
        or "alive" in subprocess.run(["docker", "exec", "woo-db", "mariadb-admin", "-uwp", "-pwp", "ping"],
                                     capture_output=True, text=True).stdout, "mariadb", timeout=120)
    time.sleep(5)
    wpcli("core", "install", f"--url={wp}", "--title=Woo", "--admin_user=admin", "--admin_password=pw-admin-1",
          "--admin_email=a@example.com", "--skip-email")
    wpcli("plugin", "install", "woocommerce", "--activate", *([f"--version={WC_VERSION}"] if WC_VERSION else []))
    print("      WordPress " + wpcli("core", "version") + ", WooCommerce " + wpcli("eval", "echo WC()->version;")
          + ", PHP " + wpcli("eval", "echo PHP_VERSION;"), flush=True)
    # Turn the plugin on and make sure it stays on. WooCommerce finishes its own set-up in the
    # background right after it is installed, and a write from that can undo an activation
    # made at the same moment, so check a few seconds later and activate again if needed.
    for attempt in range(1, 7):
        said = wpcli("plugin", "activate", "ebp-bitcoin")
        time.sleep(4)
        active = wpcli("plugin", "list", "--status=active", "--field=name").split()
        print(f"      activate ebp-bitcoin (try {attempt}): {said.strip()!r}; active now: {active}", flush=True)
        if "ebp-bitcoin" in active:
            break
    assert "ebp-bitcoin" in active, "the plugin would not stay active"
    wpcli("option", "update", "woocommerce_currency", "USD")
    wpcli("option", "update", "woocommerce_ebp_bitcoin_settings", json.dumps({
        "enabled": "yes", "title": "Bitcoin", "description": "Pay with Bitcoin",
        "server_url": f"http://host.docker.internal:{EBP_PORT}", "api_key": api_key, "webhook_secret": secret,
    }), "--format=json")
    # A new WooCommerce store starts in "coming soon" mode, which shows every visitor a
    # holding page instead of the cart and checkout. A shop that takes orders has launched.
    wpcli("option", "update", "woocommerce_coming_soon", "no")
    pid = wpcli("post", "create", "--post_type=product", "--post_title=Test Mug", "--post_status=publish", "--porcelain")
    wpcli("post", "meta", "update", pid, "_regular_price", "10.00")
    wpcli("post", "meta", "update", pid, "_price", "10.00")
    wpcli("post", "meta", "update", pid, "_virtual", "yes")
    wpcli("eval", f"wp_set_object_terms({pid}, 'simple', 'product_type');")

    state = {}

    @step("WooCommerce lists Bitcoin as an available payment method")
    def _():
        gws = wpcli("eval", "echo implode(',', array_keys(WC()->payment_gateways()->get_available_payment_gateways()));")
        if "ebp_bitcoin" not in gws:
            print("      DIAG gateways: " + wpcli("eval", "foreach (WC()->payment_gateways()->payment_gateways() as $id => $g) { echo $id.'='.$g->enabled.'/'.($g->is_available() ? 'available' : 'unavailable').' '; } echo ' | currency='.get_woocommerce_currency().' | settings='.json_encode(get_option('woocommerce_ebp_bitcoin_settings'));")
                  + " | plugins: " + wpcli("plugin", "list", "--fields=name,status,version", "--format=csv").replace("\n", " | "), flush=True)
        assert "ebp_bitcoin" in gws, gws

    @step("block checkout script is registered for the Bitcoin method")
    def _():
        wpcli("eval", "echo 1;")  # warm up
        # The default Checkout page uses the block; render it and look for our script.
        page_id = wpcli("option", "get", "woocommerce_checkout_page_id")
        code, _, body = http("GET", f"{wp}/?page_id={page_id}")
        assert code == 200, code
        if b"ebp-bitcoin-blocks" not in body:
            diag("block checkout page", body)
        assert b"ebp-bitcoin-blocks" in body, "block script handle missing from the checkout page"

    @step("checkout via the Store API redirects to the EBP checkout page")
    def _():
        code, hdr, cart = jhttp("GET", f"{wp}/?rest_route=/wc/store/v1/cart")
        assert code == 200, (code, cart)
        nonce = hdr.get("Nonce") or hdr.get("nonce")
        token = hdr.get("Cart-Token") or hdr.get("cart-token")
        h = {"Nonce": nonce, "Cart-Token": token}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/cart/add-item", {"id": int(pid), "quantity": 1}, h)
        assert code in (200, 201), (code, str(r)[:300])
        addr = {"first_name": "Ada", "last_name": "Lovelace", "address_1": "1 Main St", "city": "Austin",
                "state": "TX", "postcode": "78701", "country": "US", "email": "ada@example.com", "phone": ""}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/checkout", {
            "billing_address": addr, "shipping_address": addr, "payment_method": "ebp_bitcoin", "payment_data": []}, h)
        assert code == 200, (code, str(r)[:600])
        assert r["payment_result"]["payment_status"] == "success", r
        url = r["payment_result"]["redirect_url"]
        assert url.startswith(f"{base}/i/"), url
        state["order"] = r["order_id"]
        state["invoice"] = url.rsplit("/", 1)[1]
        status = wpcli("eval", f"echo wc_get_order({state['order']})->get_status();")
        assert status == "on-hold", status

    def order_status():
        return wpcli("eval", f"echo wc_get_order({state['order']})->get_status();")

    @step("the EBP checkout page links back to the shop's order page")
    def _():
        code, _, d = jhttp("GET", f"{base}/i/{state['invoice']}/json")
        assert code == 200 and d.get("return_url", "").startswith(f"{wp}/"), d
        assert f"order-received/{state['order']}" in d["return_url"] or f"order_id={state['order']}" in d["return_url"] or "key=wc_order" in d["return_url"], d["return_url"]

    inv_auth = {"authorization": f"Bearer {api_key}"}

    @step("the invoice is for the order total and carries the order reference")
    def _():
        code, _, inv = jhttp("GET", f"{base}/api/v1/invoices/{state['invoice']}", headers=inv_auth)
        assert code == 200 and inv["order_id"] == f"wc-{state['order']}", inv
        assert inv["fiat_currency"] == "USD" and inv["fiat_amount"] in ("10.00", "10"), inv
        state["inv"] = inv

    want_version = re.search(r"define\( 'EBP_BITCOIN_VERSION', '([^']+)' \)",
                             open(os.path.join(PLUGIN_DIR, "ebp-bitcoin.php")).read()).group(1)

    @step("the payment server noticed which plugin version the shop runs (Home's plugin line depends on it)")
    def _():
        # The shop just created an invoice through the real plugin and real WordPress, so the server
        # must have saved the plugin's version from that request (Home says when it is older).
        want = want_version
        c = sqlite3.connect(os.path.join(data, "ebp.sqlite3"))
        row = c.execute("SELECT value FROM settings WHERE key = 'shop_plugin_version'").fetchone()
        c.close()
        assert row is not None, "the server saved no plugin version after the shop made an invoice"
        assert row[0] == want, (row[0], want)

    @step("an older plugin is noticed even when the host changes the shop's user agent")
    def _():
        # A plugin from before the version header, on a host that rewrites the user agent: the
        # request names no version and no WordPress user agent. The store is notified at the plugin's
        # own address, which is what tells the server the shop runs the plugin.
        c = sqlite3.connect(os.path.join(data, "ebp.sqlite3"))
        c.execute("DELETE FROM settings WHERE key = 'shop_plugin_version'")
        c.commit()
        code, _, _ = http("GET", f"{base}/api/v1/invoices?limit=1", headers={**inv_auth, "user-agent": "managed-host-proxy/1.0"})
        assert code == 200, code
        row = c.execute("SELECT value FROM settings WHERE key = 'shop_plugin_version'").fetchone()
        assert row is not None and row[0] == "unreported", row
        # Back to what the real plugin says, so later steps see the real state.
        code, _, _ = http("GET", f"{base}/api/v1/invoices?limit=1", headers={**inv_auth, "x-ebp-plugin-version": want_version})
        row = c.execute("SELECT value FROM settings WHERE key = 'shop_plugin_version'").fetchone()
        c.close()
        assert code == 200 and row[0] == want_version, (code, row)

    @step("a forged webhook is refused and changes nothing")
    def _():
        body = json.dumps({"event": "invoice.paid", "invoice_id": state["invoice"]}).encode()
        code, _, _ = http("POST", f"{wp}/?wc-api=ebp_bitcoin", raw=body,
                          headers={"x-ebp-signature": f"t={int(time.time())},v1={'0' * 64}"})
        assert code == 401, code
        code, _, _ = http("POST", f"{wp}/?wc-api=ebp_bitcoin", raw=body)
        assert code == 401, code
        assert order_status() == "on-hold"

    @step("a correctly signed notice for a payment that never happened does not mark the order paid")
    def _():
        body = json.dumps({"event": "invoice.paid", "invoice_id": state["invoice"]}).encode()
        t = int(time.time())
        sig = hmac.new(secret.encode(), f"{t}.".encode() + body, hashlib.sha256).hexdigest()
        code, _, _ = http("POST", f"{wp}/?wc-api=ebp_bitcoin", raw=body, headers={"x-ebp-signature": f"t={t},v1={sig}"})
        assert code == 200, code
        assert order_status() == "on-hold", "the shop must re-check with the server before trusting the notice"

    @step("a partial payment is noted but the order stays on hold")
    def _():
        fake(action="pay_ark", address=state["inv"]["ark_address"], sats=1000)
        wait_for(lambda: "Partial Bitcoin payment" in wpcli(
            "eval", f"foreach (wc_get_order({state['order']})->get_customer_order_notes() as $n) {{}} "
                    f"foreach (wc_get_order_notes(['order_id'=>{state['order']}]) as $n) echo $n->content.'|';"), "partial note")
        assert order_status() == "on-hold"

    @step("paying the rest marks the order paid by itself")
    def _():
        total = state["inv"]["amount_sats"]
        fake(action="pay_ark", address=state["inv"]["ark_address"], sats=total - 1000)
        wait_for(lambda: order_status() in ("processing", "completed"), "order to be marked paid", timeout=90)

    @step("a repeated notice does not pay the order twice")
    def _():
        body = json.dumps({"event": "invoice.paid", "invoice_id": state["invoice"]}).encode()
        t = int(time.time())
        sig = hmac.new(secret.encode(), f"{t}.".encode() + body, hashlib.sha256).hexdigest()
        before = wpcli("eval", f"echo count(wc_get_order_notes(['order_id'=>{state['order']}]));")
        code, _, _ = http("POST", f"{wp}/?wc-api=ebp_bitcoin", raw=body, headers={"x-ebp-signature": f"t={t},v1={sig}"})
        assert code == 200
        after = wpcli("eval", f"echo count(wc_get_order_notes(['order_id'=>{state['order']}]));")
        assert before == after, (before, after)

    @step("shop-side tripwire: a dead payment server is noticed after three checks and clears on recovery")
    def _():
        good = f"http://host.docker.internal:{EBP_PORT}"
        setv = lambda url: wpcli("eval", "$s=get_option('woocommerce_ebp_bitcoin_settings'); "
                                 f"$s['server_url']='{url}'; update_option('woocommerce_ebp_bitcoin_settings',$s);")
        codes = lambda: wpcli("--user=admin", "eval", "echo implode(',', array_column(EBP_Watch::run(), 0));")
        try:
            c0 = codes()
            assert c0 == "", f"healthy server, nothing to report (got {c0!r})"
            f0 = wpcli("eval", "echo (int) get_option('ebp_bitcoin_health_failures', 0);")
            why = wpcli("eval", "$s=get_option('woocommerce_ebp_bitcoin_settings'); $h=(new EBP_Client($s['server_url'],$s['api_key']))->health(); echo is_wp_error($h) ? $s['server_url'].' '.$h->get_error_message() : 'ok';")
            assert f0 == "0", f"a healthy check must leave the failure counter at 0 (got {f0!r}; health says: {why})"
            setv("http://127.0.0.1:9")
            c1, c2 = codes(), codes()
            assert c1 == "" and c2 == "", f"two failed checks are tolerated (got {c1!r}, {c2!r})"
            c3 = codes()
            assert c3 == "server_down", f"the third failed check must warn (got {c3!r})"
            notice = wpcli("--user=admin", "eval", "ob_start(); EBP_Watch::notice(); echo strlen(ob_get_clean()) > 0 ? 'shown' : 'hidden';")
            assert notice == "shown", notice
        finally:
            setv(good)
        assert codes() == "", "recovered"
        gone = wpcli("--user=admin", "eval", "ob_start(); EBP_Watch::notice(); echo strlen(ob_get_clean()) > 0 ? 'shown' : 'hidden';")
        assert gone == "hidden", gone

    @step("an order whose total changed after checkout is NOT marked paid when the old invoice is paid")
    def _():
        code, hdr, _c = jhttp("GET", f"{wp}/?rest_route=/wc/store/v1/cart")
        h = {"Nonce": hdr.get("Nonce") or hdr.get("nonce"), "Cart-Token": hdr.get("Cart-Token") or hdr.get("cart-token")}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/cart/add-item", {"id": int(pid), "quantity": 1}, h)
        assert code in (200, 201), (code, str(r)[:300])
        addr = {"first_name": "Grace", "last_name": "Hopper", "address_1": "2 Main St", "city": "Austin",
                "state": "TX", "postcode": "78701", "country": "US", "email": "grace@example.com", "phone": ""}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/checkout", {
            "billing_address": addr, "shipping_address": addr, "payment_method": "ebp_bitcoin", "payment_data": []}, h)
        assert code == 200, (code, str(r)[:600])
        order2 = r["order_id"]
        inv_id = r["payment_result"]["redirect_url"].rsplit("/", 1)[1]
        assert order2 != state["order"], "second checkout must create a new order"
        wpcli("eval", f"$o=wc_get_order({order2}); $o->set_total(25); $o->save();")
        code, _, inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)
        assert code == 200, (code, inv)
        fake(action="pay_ark", address=inv["ark_address"], sats=inv["amount_sats"])
        notes = lambda: wpcli("eval", f"foreach (wc_get_order_notes(['order_id'=>{order2}]) as $n) echo $n->content.'|';")
        wait_for(lambda: "NOT marked paid" in notes(), "mismatch note", timeout=90)
        st = wpcli("eval", f"echo wc_get_order({order2})->get_status();")
        assert st == "on-hold", st

    @step("a payment to an order's earlier invoice still completes the order")
    def _():
        # The server makes a new invoice when an order's amount changes and the
        # shop then remembers only the newest; an older one can still be paid.
        code, hdr, _c = jhttp("GET", f"{wp}/?rest_route=/wc/store/v1/cart")
        h = {"Nonce": hdr.get("Nonce") or hdr.get("nonce"), "Cart-Token": hdr.get("Cart-Token") or hdr.get("cart-token")}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/cart/add-item", {"id": int(pid), "quantity": 1}, h)
        assert code in (200, 201), (code, str(r)[:300])
        addr = {"first_name": "Mary", "last_name": "Jackson", "address_1": "4 Main St", "city": "Austin",
                "state": "TX", "postcode": "78701", "country": "US", "email": "mj@example.com", "phone": ""}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/checkout", {
            "billing_address": addr, "shipping_address": addr, "payment_method": "ebp_bitcoin", "payment_data": []}, h)
        assert code == 200, (code, str(r)[:600])
        order4 = r["order_id"]
        inv_id = r["payment_result"]["redirect_url"].rsplit("/", 1)[1]
        # As if a newer invoice had replaced it in the shop's memory.
        wpcli("eval", f"$o=wc_get_order({order4}); $o->update_meta_data('_ebp_invoice_id','inv_newer_one'); $o->save();")
        code, _, inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)
        assert code == 200, (code, inv)
        fake(action="pay_ark", address=inv["ark_address"], sats=inv["amount_sats"])
        st = lambda: wpcli("eval", f"echo wc_get_order({order4})->get_status();")
        wait_for(lambda: st() in ("processing", "completed"), "order paid through its earlier invoice", timeout=90)

    @step("an order whose payment notice never arrived is completed by the hourly check")
    def _():
        code, hdr, _c = jhttp("GET", f"{wp}/?rest_route=/wc/store/v1/cart")
        h = {"Nonce": hdr.get("Nonce") or hdr.get("nonce"), "Cart-Token": hdr.get("Cart-Token") or hdr.get("cart-token")}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/cart/add-item", {"id": int(pid), "quantity": 1}, h)
        assert code in (200, 201), (code, str(r)[:300])
        addr = {"first_name": "Katherine", "last_name": "Johnson", "address_1": "3 Main St", "city": "Austin",
                "state": "TX", "postcode": "78701", "country": "US", "email": "kj@example.com", "phone": ""}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/checkout", {
            "billing_address": addr, "shipping_address": addr, "payment_method": "ebp_bitcoin", "payment_data": []}, h)
        assert code == 200, (code, str(r)[:600])
        order3 = r["order_id"]
        inv_id = r["payment_result"]["redirect_url"].rsplit("/", 1)[1]
        status3 = lambda: wpcli("eval", f"echo wc_get_order({order3})->get_status();")
        set_secret = lambda v: wpcli("eval", "$s=get_option('woocommerce_ebp_bitcoin_settings'); "
                                     f"$s['webhook_secret']='{v}'; update_option('woocommerce_ebp_bitcoin_settings',$s);")
        # A wrong secret here makes the shop refuse the notice, as if it never arrived.
        set_secret("wrong-secret-for-this-test")
        try:
            code, _, inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)
            assert code == 200, (code, inv)
            fake(action="pay_ark", address=inv["ark_address"], sats=inv["amount_sats"])
            wait_for(lambda: jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2].get("status") == "paid",
                     "server to see the payment", timeout=90)
            # The server sends queued notices every 5 seconds; give it time to try
            # (and be refused) before the right secret goes back in. Its retry
            # comes 30 seconds after that refusal.
            time.sleep(10)
            assert status3() == "on-hold", "the refused notice must not have marked the order paid"
        finally:
            set_secret(secret)
        # The server retries a refused notice after 30 seconds; run the hourly
        # check straight away so it is the check, not the retry, that completes it.
        wpcli("--user=admin", "eval", "EBP_Watch::run();")
        assert status3() in ("processing", "completed"), status3()
        notes = wpcli("eval", f"foreach (wc_get_order_notes(['order_id'=>{order3}]) as $n) echo $n->content.'|';")
        assert "Found by the hourly check" in notes, notes[:500]

    # ------------------------------------------------------------ order paths
    cart_url = f"{wp}/?rest_route=/wc/store/v1/cart"
    addr_for = lambda first, email: {"first_name": first, "last_name": "Tester", "address_1": "9 Main St", "city": "Austin",
                                     "state": "TX", "postcode": "78701", "country": "US", "email": email, "phone": ""}

    def place_order(first):
        """A customer checks out with Bitcoin through the Store API; returns (order id, invoice id)."""
        code, hdr, _c = jhttp("GET", cart_url)
        h = {"Nonce": hdr.get("Nonce") or hdr.get("nonce"), "Cart-Token": hdr.get("Cart-Token") or hdr.get("cart-token")}
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/cart/add-item", {"id": int(pid), "quantity": 1}, h)
        assert code in (200, 201), (code, str(r)[:300])
        a = addr_for(first, f"{first.lower()}@example.com")
        code, _, r = jhttp("POST", f"{wp}/?rest_route=/wc/store/v1/checkout", {
            "billing_address": a, "shipping_address": a, "payment_method": "ebp_bitcoin", "payment_data": []}, h)
        assert code == 200, (code, str(r)[:600])
        return r["order_id"], r["payment_result"]["redirect_url"].rsplit("/", 1)[1]

    order_state = lambda oid: wpcli("eval", f"echo wc_get_order({oid})->get_status();")
    order_notes = lambda oid: wpcli("eval", f"foreach (wc_get_order_notes(['order_id'=>{oid}]) as $n) echo $n->content.'|';")
    paid_states = ("processing", "completed")

    def db_run(sql, *args):
        c = sqlite3.connect(os.path.join(data, "ebp.sqlite3"), timeout=30)
        try:
            cur = c.execute(sql, args)
            c.commit()
            return cur.fetchall()
        finally:
            c.close()

    def let_window_end(inv_id):
        """The payment window ended five minutes ago; the server notices within a second."""
        db_run("UPDATE invoices SET expires_at = CAST(strftime('%s','now') AS INTEGER) - 300 WHERE id = ?", inv_id)
        wait_for(lambda: jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2].get("status") == "expired",
                 "server to mark the invoice expired", timeout=30)

    @step("classic (shortcode) checkout offers Bitcoin and sends the customer to the EBP checkout page")
    def _():
        page = wpcli("post", "create", "--post_type=page", "--post_title=Classic Checkout", "--post_status=publish",
                     "--post_content=[woocommerce_checkout]", "--porcelain")
        old_page = wpcli("option", "get", "woocommerce_checkout_page_id")
        wpcli("option", "update", "woocommerce_checkout_page_id", page)
        try:
            opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(CookieJar()))

            def fetch(url, form=None):
                req = urllib.request.Request(url, data=urllib.parse.urlencode(form).encode() if form else None)
                try:
                    with opener.open(req, timeout=60) as r:
                        return r.status, r.read().decode(errors="replace")
                except urllib.error.HTTPError as e:
                    return e.code, e.read().decode(errors="replace")

            code, _ = fetch(f"{wp}/?add-to-cart={pid}")
            assert code == 200, code
            code, html = fetch(f"{wp}/?page_id={page}")
            assert code == 200, code
            if "payment_method_ebp_bitcoin" not in html:
                diag("classic checkout page", html)
            assert "payment_method_ebp_bitcoin" in html, "the classic checkout does not list Bitcoin"
            nonce = re.search(r'woocommerce-process-checkout-nonce"[^>]*?value="([^"]+)"', html)
            assert nonce, "no checkout nonce on the classic checkout page"
            code, body = fetch(f"{wp}/?wc-ajax=checkout", {
                "billing_first_name": "Classic", "billing_last_name": "Tester", "billing_country": "US",
                "billing_address_1": "9 Main St", "billing_city": "Austin", "billing_state": "TX", "billing_postcode": "78701",
                "billing_phone": "5125550100", "billing_email": "classic@example.com", "order_comments": "",
                "payment_method": "ebp_bitcoin", "woocommerce-process-checkout-nonce": nonce.group(1),
                "_wp_http_referer": f"/?page_id={page}"})
            res = json.loads(body[body.index("{"):])
            assert res.get("result") == "success", str(res)[:600]
            assert res["redirect"].startswith(f"{base}/i/"), res["redirect"]
            inv_id = res["redirect"].rsplit("/", 1)[1]
            oid = wpcli("eval", f"$o = wc_get_orders(['meta_key'=>'_ebp_invoice_id','meta_value'=>'{inv_id}','limit'=>1,'return'=>'ids']); echo $o ? $o[0] : '';")
            assert oid, "the classic checkout made no order for that invoice"
            assert order_state(oid) == "on-hold", order_state(oid)
            code, _, inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)
            assert code == 200 and inv["order_id"] == f"wc-{oid}", inv
            fake(action="pay_ark", address=inv["ark_address"], sats=inv["amount_sats"])
            wait_for(lambda: order_state(oid) in paid_states, "classic order to be marked paid", timeout=90)
        finally:
            wpcli("option", "update", "woocommerce_checkout_page_id", old_page)

    @step("an unpaid order is cancelled when its payment window ends, and stays cancelled after the hourly check")
    def _():
        oid, inv_id = place_order("Expiry")
        assert order_state(oid) == "on-hold"
        let_window_end(inv_id)
        wait_for(lambda: order_state(oid) == "cancelled", "order to be cancelled by the expired notice", timeout=90)
        assert "payment window ended" in order_notes(oid), order_notes(oid)[:400]
        wpcli("--user=admin", "eval", "EBP_Watch::run();")
        assert order_state(oid) == "cancelled", order_state(oid)

    @step("a full payment shortly after the window completes the cancelled order, with a note to check stock")
    def _():
        oid, inv_id = place_order("Late")
        let_window_end(inv_id)
        wait_for(lambda: order_state(oid) == "cancelled", "order to be cancelled", timeout=90)
        inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2]
        fake(action="pay_ark", address=inv["ark_address"], sats=inv["amount_sats"])
        wait_for(lambda: order_state(oid) in paid_states, "cancelled order to be completed by the late payment", timeout=90)
        notes = order_notes(oid)
        assert "arrived after this order was cancelled" in notes, notes[:500]
        assert "Bitcoin payment received" in notes, notes[:500]

    @step("a part payment after the window changes nothing: the order stays cancelled and the money is recorded")
    def _():
        oid, inv_id = place_order("Partial")
        let_window_end(inv_id)
        wait_for(lambda: order_state(oid) == "cancelled", "order to be cancelled", timeout=90)
        inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2]
        half = inv["amount_sats"] // 2
        fake(action="pay_ark", address=inv["ark_address"], sats=half)
        wait_for(lambda: db_run("SELECT COALESCE(SUM(amount_sats),0) FROM unmatched_payments WHERE address = ?", inv["ark_address"])[0][0] == half,
                 "the server to record the late part payment", timeout=60)
        wpcli("--user=admin", "eval", "EBP_Watch::run();")
        assert order_state(oid) == "cancelled", order_state(oid)
        assert jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2]["status"] == "expired"

    @step("a lost 'paid' notice is sent again by the server and completes the order without the hourly check")
    def _():
        oid, inv_id = place_order("Resend")
        set_secret = lambda v: wpcli("eval", "$s=get_option('woocommerce_ebp_bitcoin_settings'); "
                                     f"$s['webhook_secret']='{v}'; update_option('woocommerce_ebp_bitcoin_settings',$s);")
        set_secret("wrong-secret-for-this-test")
        try:
            inv = jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2]
            fake(action="pay_ark", address=inv["ark_address"], sats=inv["amount_sats"])
            wait_for(lambda: jhttp("GET", f"{base}/api/v1/invoices/{inv_id}", headers=inv_auth)[2].get("status") == "paid",
                     "server to see the payment", timeout=90)
            time.sleep(10)
            assert order_state(oid) == "on-hold", "the refused notice must not have marked the order paid"
        finally:
            set_secret(secret)
        # No hourly check here: the server's own retry (30 seconds after the refusal) must do it.
        wait_for(lambda: order_state(oid) in paid_states, "the server's second try to complete the order", timeout=120)

    @step("deleting the plugin removes the API key and signing secret from the database")
    def _():
        has = lambda: wpcli("eval", "echo false === get_option('woocommerce_ebp_bitcoin_settings', false) ? 'gone' : 'present';")
        assert has() == "present", "settings should exist before uninstall"
        wpcli("plugin", "deactivate", "ebp-bitcoin")
        wpcli("plugin", "uninstall", "ebp-bitcoin", "--skip-delete")
        assert has() == "gone", "settings (API key, secret) must be removed on uninstall"


try:
    main()
except Exception as e:  # noqa: BLE001
    print(f"FAIL  setup: {e!r}"[:1500], flush=True)
    results.append(("setup", False))
finally:
    for n in ("ebp", "fake"):
        p = os.path.join(tmp, f"{n}.log")
        if os.path.exists(p) and any(not ok for _, ok in results):
            print(f"--- {n}.log (tail)\n" + open(p).read()[-2500:])
    if any(not ok for _, ok in results):
        print("--- wordpress log\n" + sh("docker", "logs", "--tail", "40", "woo-wp", check=False, capture=True))
    cleanup()
    shutil.rmtree(tmp, ignore_errors=True)

failed = [n for n, ok in results if not ok]
print(f"\n{len(results) - len(failed)}/{len(results)} steps passed")
sys.exit(1 if failed else 0)
