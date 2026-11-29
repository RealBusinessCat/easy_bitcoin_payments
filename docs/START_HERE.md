# Start here

Easy Bitcoin Payments (EBP) lets your WooCommerce shop take Bitcoin into a
wallet **you** control, with no company in the middle. This page takes you from
nothing to a first paid test order. It uses a small DigitalOcean server, and you
do not need a terminal.

> **These steps are a guide, not an exact script.** Websites and hosting services change their screens often, so what you see may differ a little from the words here.
> If something does not match what you see, or you get stuck, copy this page
> into an AI assistant (or give it this link: <https://github.com/reya01/easy_bitcoin_payments/blob/main/docs/START_HERE.md>), tell it which
> service you use, and ask it to help you work out the equivalent steps.
> **Never give an AI, or anyone, your passwords, API key, signing secret or
> recovery words.** Describe what you see instead, or hide those values first.

**This page sets up a test server with play money (signet).** Real bitcoin
(mainnet) is possible and has been tried end to end with small amounts of real
money, but it is still experimental; it has
to be chosen before setup, so read [Real money (experimental)](#real-money-experimental)
first if you want it.

> **Browsers.** We only test with Google Chrome and Brave, with and without the Mullvad and Obscura VPNs. We do not plan to support other browsers, so please do not open issues about them.

**You need**

- A DigitalOcean account with a payment method (the server costs about $12 a month).
- A WooCommerce shop with a **public** web address, where you are an admin.
  Make sure your host runs a current PHP version (WordPress: **Tools → Site
  Health → Info → Server**); see [Keep your shop patched](WOOCOMMERCE.md#keep-your-shop-patched).
- The plugin file `ebp-bitcoin-woocommerce.zip`, downloaded from the [Releases page](https://github.com/reya01/easy_bitcoin_payments/releases) (open the top release, look under **Assets**) and saved where your browser can reach it.
- A free Ark wallet app on your phone, where your money will go: **Noah** on Android or
  **Arké** on iPhone. Install it before you start.
- Free play coins from <https://signet.2nd.dev/> (needs a GitHub login; they take
  5 to 10 minutes to arrive).
- Pen and paper (for 12 recovery words) and a password manager, open and ready.
- About an hour, mostly waiting.

> **When you'll need the Console.** Setup itself needs no terminal. A few things later use your payment server's **Console** (at your hosting company: in DigitalOcean, your Droplet, then **Console**; it is not your WooCommerce site). Each has a copy-paste guide:
>
> - You forgot your admin password: [reset it](IF_SOMETHING_LOOKS_WRONG.md#2-you-think-someone-saw-your-recovery-words-or-your-admin-password)
> - You lost your phone (two-step sign-in) and have no backup codes: [same guide](IF_SOMETHING_LOOKS_WRONG.md#2-you-think-someone-saw-your-recovery-words-or-your-admin-password)
> - You want to install a software update: [UPGRADING.md](UPGRADING.md)
> - You want a fixed address (your own domain): [Later](#later)
> - You want a first real-money test limited to 5,000 sats: [Real money](#real-money-experimental)

## 1. Copy the setup text

DigitalOcean will ask for a block of setup text. Copy it first.

Open <https://github.com/reya01/easy_bitcoin_payments/blob/main/deploy/cloud-init.yaml>
and tap the **copy icon** at the top right of the file. (Same file, without its
comments, shown here in case you prefer to copy it from this page.)

```
#cloud-config
package_update: true
package_upgrade: true
packages:
  - git
  - curl
  - ca-certificates
  - docker.io
  - docker-compose-v2
runcmd:
  - [ sh, -c, "git clone --depth 1 --branch main https://github.com/reya01/easy_bitcoin_payments.git /opt/ebp" ]
  - [ sh, -c, "/opt/ebp/scripts/vps-setup.sh > /var/log/ebp-vps-setup.log 2>&1" ]
```

Paste it exactly, starting with the `#cloud-config` line.

## 2. Create the server

1. Sign in at digitalocean.com, then **Create → Droplets**.
2. **Region:** we recommend **San Francisco 3 (SFO3)**, which offers the Basic
   plan used in step 4. Another region works too, but not every region offers
   every size; if you cannot find the **Basic** plan in step 4, go back and pick
   another region.
3. **Image:** Ubuntu **24.04 (LTS) x64**.
4. **Size:** **Basic → Regular → 2 GB / 1 CPU** (about $12/month) or bigger.
5. **Authentication:** choose **Password** and save it in your password manager.
6. Scroll to **Advanced Options** (open it), tick **Add Initialization scripts
   (free)**, and **paste** the setup text into the box that appears.
7. Click **Create Droplet**.

DigitalOcean's screens change from time to time. If a label differs, look for
"user data", "startup script" or "cloud-init".

## 3. Wait, then check it is ready

Installing takes **15 to 30 minutes**. Until then there is nothing to see: the
green "Active" dot only means the empty server is on.

1. Open your Droplet and click **Console** (top right). Click inside it and press
   **Enter**. If it asks you to log in, use `root` and your Droplet password.
2. **A box titled "Easy Bitcoin Payments" showing a web address and a SETUP CODE**
   means the install finished.
3. Just a plain `login:` prompt means it is still installing. Wait 5 minutes and
   look again.
4. A box saying "No setup code yet" or "still starting": wait 2 minutes, log in as
   `root`, type `ebp-info` and press Enter.
5. It is truly ready when the web address opens in your browser with a padlock
   and asks for the code. If it does not open, wait 5 minutes and try again.

If nothing has appeared after 30 minutes, log in and run `cloud-init status` and
`tail -n 40 /var/log/ebp-vps-setup.log`. If you share those lines, delete the one
containing the SETUP CODE. If the address never opens, check that a DigitalOcean
**Firewall** (if you made one) allows ports 80 and 443.

## 4. Finish setup in your browser

Open the web address from the box (it ends in `/setup`) and follow the page:

1. **Setup code.** Type the code from the box.
2. **Create wallet.** One button.
3. **Recovery words.** 12 words, shown for 60 seconds at a time. Write them on
   paper, twice, and keep the copies in different places. Never photograph them
   or type them anywhere else. You will be asked for three of them to prove you
   wrote them down. Anyone with these words can take the wallet's money.
4. **Store name and admin password.** The password must be at least 16
   characters (four random words works well). It signs you in to the admin page
   and locks your backups.
5. **Where your money goes.** Choose **Ark wallet** (recommended: your money is moved to your own
   wallet at very small amounts). In Noah or Arké, open Receive, copy the Ark address and paste it.
   (Already use an on-chain wallet such as Sparrow? Choose **On-chain Bitcoin wallet** instead.) For play
   money it starts with `tark1` (Ark) or `tb1` (on-chain); on a real-money server
   `ark1` (Ark) or `bc1` (on-chain; older wallets also `1` or `3`). This is required. You
   can change it later in Settings (a change waits a day for safety).
6. **API key.** Shown once. Save it in your password manager.
7. **Finish.** The server restarts once, so the page may not answer for about a
   minute. Then open `/admin` on the same address and sign in with your password.

### Turn on two-step sign-in (recommended)

The first time you sign in, the Home page offers a second lock: besides your
password, you type a 6-digit code from an app on your phone (Google
Authenticator, Microsoft Authenticator, Authy or 1Password all work). That way
someone who learns your password still cannot sign in or change where your money
goes. Tap **Turn on**, scan the picture with the app, type the code, and save the
10 backup codes it shows (each works once if you lose your phone). You can skip it
and use a password only, which is less secure, and turn it on later in
**Settings**.

## 5. Make a test payment

This step is optional but recommended. Setup's last page and the admin Home both offer a 1,000-sat Lightning test ("Try a test payment"), and you can skip it. On a real-money server it is a real payment: it lands on your server like any other sale and is paid out later. Keep a few spare sats in your wallet for the Lightning fee, and if it has not turned Paid in about 2 minutes, wait and check again rather than paying twice.

1. Admin page → **Payments** → **Try a payment** → **Create a test payment
   request** → **Open the checkout page**. It shows a QR code, normally for a
   Lightning payment, with the amount in sats and its dollar value.
2. In your wallet choose Send, scan the QR and confirm. The page flips to
   **Paid** within seconds.
3. To pay with Ark instead, choose **Ark (also fast)** under the code on the
   checkout page (a check mark shows which one is chosen, and you can switch
   back to **Lightning (fast)** any time). Your wallet must support Ark. The **Copy** button always copies
   what is shown. EBP takes no regular (on-chain) Bitcoin payments.

## 6. Connect your shop

Follow [WOOCOMMERCE.md](WOOCOMMERCE.md) (about 10 minutes). It uses two places and
says which one each step is in: **your payment server** (the admin page you just set up) and
**your WooCommerce site** (your shop's WordPress admin). Your payment server's
**Connect** tab gives you what the plugin asks for, one numbered step at a time.
Finish by sending a test notification and placing a small test order.

## 7. Keep a backup

Admin page → **Settings → Download a backup**. Copy the file somewhere that is not
the server. It is locked with your admin password, so download a fresh one after
changing the password. Then check it: **Settings → Check a backup**, choose the
file, type the password. It tells you whether the backup opens and what it holds
(nothing is changed and the file is not kept). Details and how to restore:
[RECIPE_BACKUP.md](RECIPE_BACKUP.md).

## You are done when

- [ ] `/admin` opens after you sign in, and **Home** says everything is OK.
- [ ] Two-step sign-in is on (Settings), with your backup codes saved, or you chose password only.
- [ ] A test payment shows **Paid** and appears under **Payments**.
- [ ] On your payment server's **Connect** tab, **Send a test notification** says "Your shop received the test."
- [ ] A small test order on your WooCommerce site moved to Processing by itself.
- [ ] You downloaded a backup, checked that it opens, and stored it away from the server.
- [ ] Your recovery words are on paper in two places.

## Real money (experimental)

A server is either play money or real money, for good: its wallet is made for
one network when you press **Create wallet**. To use real bitcoin:

1. Use a **new** server (an existing play-money server cannot be switched).
2. **On the setup page, at Create your wallet:** set **Network** to **Mainnet:
   real bitcoin (experimental)**. Read the warning, tick the box, and leave the
   Ark server as the page fills it in (`ark.second.tech`). Your Ark payout wallet
   must also use `ark.second.tech`.
3. Optional, for a first test: limit any single payment to 5,000 sats. **In the
   server's Console** (log in as `root`): `cd /opt/ebp`, then
   `echo "EBP_MAX_INVOICE_SATS=5000" >> .env`, then `./scripts/start.sh`.
4. Test with a product priced under one dollar. Keep only small amounts on this
   server: the emergency withdrawal (in Settings; turning it on sets fee money aside) has been run
   once from start to finish on real money (about a day, about 0.7% in fees) but is new.

At the end of setup the server restarts once by itself to switch to real
money; if the page stops answering for about a minute, wait, then refresh.

(Advanced: `EBP_MODE=live` in `.env` before setup makes Mainnet the page's
default instead of Signet. Once the wallet exists, the network chosen on the
page always wins.)

## Later

- **A nicer address, later.** The free `sslip.io` address is built from the server's IP,
  so it changes if you rebuild the server: reserve the IP in DigitalOcean (**Networking →
  Reserved IPs**) to keep it. Once you are comfortable with EBP, you can move to your own
  domain, like `pay.myshop.com`, with the old address kept as a backup:
  [OWN_DOMAIN.md](OWN_DOMAIN.md) (in testing; Cloudflare is the easy path).
- **Updating.** Nothing updates itself. The admin Home page tells you when a new
  version exists: [UPGRADING.md](UPGRADING.md).
- **Something looks wrong:** [IF_SOMETHING_LOOKS_WRONG.md](IF_SOMETHING_LOOKS_WRONG.md)
  (money going to the wrong place, a leaked password or key) and
  [KNOWN_ISSUES.md](KNOWN_ISSUES.md).
- **Start over:** before setup is finished, destroy the Droplet and make a new one.

## Other options

- **Comfortable with a terminal, on another VPS:** [START_HERE_ADVANCED.md](START_HERE_ADVANCED.md).
- **Another hosting company, Render, or your own computer:** [OTHER_HOSTS.md](OTHER_HOSTS.md).
- **Shopify:** not supported. WooCommerce comes first; Shopify is planned for a much later release. [Notes](dev/SHOPIFY.md).
- **Later ideas:** optional checkout address verification with Branta. [Notes](dev/BRANTA.md).
- **Developers:** [dev/TECHNICAL.md](dev/TECHNICAL.md).

## Glossary

- **Signet:** a practice Bitcoin network with worthless coins.
- **Mainnet:** real Bitcoin. A server set to `EBP_MODE=live` uses it.
- **Till:** the small wallet on your server that receives payments. EBP moves its
  contents to your own wallet automatically.
- **Two-step sign-in:** a second lock on the admin page: your password plus a
  6-digit code from an app on your phone.
- **Recovery words:** 12 words that can rebuild the till wallet.
- **Ark:** the payment technology EBP uses. Leave its server at the default.
- **API key:** the password your shop uses to ask EBP for payments.
- **Webhook / signing secret:** the message EBP sends your shop when an order is
  paid, and the secret that proves it came from EBP.
