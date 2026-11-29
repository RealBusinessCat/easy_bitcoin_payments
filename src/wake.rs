//! Wake-up signals that let the server react to a payment at once instead of
//! waiting for the next timer.
//!
//! Every loop that uses these keeps its timer as well: a lost or missing wake-up
//! only costs the old delay, never a payment. A wake-up carries no data and no
//! money decision; it only says "look now".
//!
//! - [`watcher`]: the wallet said something happened (a barkd notification), so
//!   the payment watcher reads the wallet history now.
//! - [`outbox`]: a payment was just credited, so the shop notifications go out now.
//! - [`invoices`]: an invoice just changed, so checkout pages waiting on
//!   `/i/{id}/status?wait=…` answer now.

use std::sync::OnceLock;

use tokio::sync::{watch, Notify};

/// Wakes the payment watcher (one stored wake-up if it is busy, never lost).
pub fn watcher() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

/// Wakes the shop-notification (webhook) dispatcher.
pub fn outbox() -> &'static Notify {
    static N: OnceLock<Notify> = OnceLock::new();
    N.get_or_init(Notify::new)
}

fn invoices_tx() -> &'static watch::Sender<u64> {
    static TX: OnceLock<watch::Sender<u64>> = OnceLock::new();
    TX.get_or_init(|| watch::channel(0).0)
}

/// A receiver that sees every later [`invoice_changed`] (it starts "seen").
pub fn invoices() -> watch::Receiver<u64> {
    invoices_tx().subscribe()
}

fn shutdown_tx() -> &'static watch::Sender<bool> {
    static TX: OnceLock<watch::Sender<bool>> = OnceLock::new();
    TX.get_or_init(|| watch::channel(false).0)
}

/// The server is stopping: waiting checkout pages get their answer now, so a
/// restart is never held up by them.
pub fn shutting_down() {
    shutdown_tx().send_replace(true);
}

/// A receiver for [`shutting_down`]; its value is `true` once the server stops.
pub fn shutdown() -> watch::Receiver<bool> {
    shutdown_tx().subscribe()
}

/// Something about an invoice changed (a payment was credited): wake the
/// checkout pages that are waiting and send the shop notifications now.
pub fn invoice_changed() {
    invoices_tx().send_modify(|n| *n = n.wrapping_add(1));
    outbox().notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_wake_up_sent_before_anyone_waits_is_kept() {
        let n = Notify::new();
        n.notify_one();
        tokio::time::timeout(Duration::from_millis(200), n.notified())
            .await
            .expect("the stored wake-up is delivered");
    }

    #[tokio::test]
    async fn waiting_pages_and_the_outbox_hear_about_a_changed_invoice() {
        let mut rx = invoices();
        let outbox_woken = tokio::spawn(async { outbox().notified().await });
        tokio::task::yield_now().await;
        invoice_changed();
        tokio::time::timeout(Duration::from_millis(500), rx.changed())
            .await
            .expect("a waiting page is told")
            .unwrap();
        tokio::time::timeout(Duration::from_millis(500), outbox_woken)
            .await
            .expect("the outbox is woken")
            .unwrap();
    }
}
