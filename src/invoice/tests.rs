/// Test helper: a canonical observed payment (ark rail, detected now,
/// unconfirmed) with per-test overrides for the fields that vary.
fn obs(invoice_id: &str, rail: &str, amount_sats: i64, vtxo_id: Option<&str>) -> ObservedPayment {
    ObservedPayment {
        invoice_id: invoice_id.to_string(),
        rail: rail.to_string(),
        amount_sats,
        received_sats: None,
        vtxo_id: vtxo_id.map(str::to_string),
        txid: None,
        detected_at: now_unix(),
        confirmed_at: None,
    }
}
use super::*;
use crate::db::Db;
use crate::store;

async fn setup() -> (Db, String) {
    let db = Db::open(":memory:").unwrap();
    let (store, _, _) = db
        .call(|conn| store::create(conn, "Test Shop", None))
        .await
        .unwrap();
    (db, store.id)
}

fn new_invoice(store_id: &str, id: &str, amount_sats: i64) -> NewInvoice {
    NewInvoice {
        id: id.to_string(),
        store_id: store_id.to_string(),
        order_id: Some("wc-1234".to_string()),
        amount_sats,
        fiat_currency: Some("EUR".to_string()),
        fiat_amount: Some("42.00".to_string()),
        rate: Some("95000.00".to_string()),
        rate_source: Some("static(config)".to_string()),
        rate_locked_at: Some(now_unix()),
        ark_address: format!("ark1q{id}"),
        expires_at: now_unix() + 1200,
        confs_required: 1,
        metadata_json: "{}".to_string(),
    }
}

#[tokio::test]
async fn a_payment_written_down_under_alerts_is_never_also_counted() {
    let (db, store_id) = setup().await;
    db.call(move |conn| {
        insert(conn, &new_invoice(&store_id, "inv_p", 1000))?;
        conn.execute(
            "INSERT INTO unmatched_payments (id, address, invoice_id, rail, amount_sats, vtxo_id, reason, detected_at, created_at)
             VALUES ('u_p', 'ark1qinv_p', 'inv_p', 'ark', 1000, 'v_parked', 'topup_window_closed', 1, 1)",
            [],
        )?;
        assert!(record_payment(conn, &obs("inv_p", "ark", 1000, Some("v_parked")))?.is_none());
        let inv = get(conn, &store_id, "inv_p")?.unwrap();
        assert_eq!((inv.status, inv.paid_sats), (InvoiceStatus::Pending, 0));
        // A different payment still counts.
        assert!(record_payment(conn, &obs("inv_p", "ark", 1000, Some("v_new")))?.is_some());
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_whole_money_supply_is_the_largest_invoice() {
    // Found by mutation testing (26 November 2026).
    let (db, store_id) = setup().await;
    db.call(move |conn| {
        assert!(insert(conn, &new_invoice(&store_id, "inv_max", MAX_INVOICE_SATS)).is_ok());
        assert!(insert(
            conn,
            &new_invoice(&store_id, "inv_over", MAX_INVOICE_SATS + 1)
        )
        .is_err());
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_expiry_sweep_returns_what_it_expired() {
    // The watcher sends "invoice.expired" for exactly these.
    let (db, store_id) = setup().await;
    db.call(move |conn| {
        let mut due = new_invoice(&store_id, "inv_due", 1000);
        due.expires_at = now_unix() - 5;
        insert(conn, &due)?;
        let mut later = new_invoice(&store_id, "inv_later", 1000);
        later.ark_address = "ark1qinv_later".into();
        insert(conn, &later)?;
        let out = expire_due(conn)?;
        assert_eq!(
            out.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["inv_due"]
        );
        assert_eq!(out[0].status, InvoiceStatus::Expired);
        assert!(expire_due(conn)?.is_empty(), "nothing twice");
        Ok(())
    })
    .await
    .unwrap();
}

#[test]
fn payment_status_math() {
    assert_eq!(status_after_payment(1000, 1000), InvoiceStatus::Paid);
    assert_eq!(status_after_payment(1001, 1000), InvoiceStatus::Overpaid);
    assert_eq!(status_after_payment(999, 1000), InvoiceStatus::Underpaid);
}

#[tokio::test]
async fn insert_and_get_roundtrip() {
    let (db, store_id) = setup().await;
    let store_id_for_insert = store_id.clone();

    let invoice = db
        .call(move |conn| insert(conn, &new_invoice(&store_id_for_insert, "inv_1", 61_000)))
        .await
        .unwrap();

    assert_eq!(invoice.status, InvoiceStatus::Pending);
    assert_eq!(invoice.amount_sats, 61_000);
    assert_eq!(invoice.paid_sats, 0);

    let fetched = db
        .call(move |conn| get(conn, &store_id, "inv_1"))
        .await
        .unwrap()
        .expect("invoice exists");
    assert_eq!(fetched.id, "inv_1");
}

#[tokio::test]
async fn invoices_are_store_scoped() {
    let (db, store_id) = setup().await;
    db.call(move |conn| insert(conn, &new_invoice(&store_id, "inv_1", 1000)))
        .await
        .unwrap();

    let other = db
        .call(|conn| get(conn, "some-other-store", "inv_1"))
        .await
        .unwrap();
    assert!(other.is_none());
}

#[tokio::test]
async fn cancel_pending_invoice() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let cancelled = db
        .call(move |conn| cancel(conn, &store_id, "inv_1"))
        .await
        .unwrap();
    assert_eq!(cancelled.status, InvoiceStatus::Cancelled);
}

#[tokio::test]
async fn cannot_cancel_twice() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let sid = store_id.clone();
    db.call(move |conn| cancel(conn, &sid, "inv_1"))
        .await
        .unwrap();

    let err = db
        .call(move |conn| cancel(conn, &store_id, "inv_1"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Conflict(_)));
}

#[tokio::test]
async fn exact_payment_marks_paid() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let (invoice, status) = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_1"))))
        .await
        .unwrap()
        .expect("payment applied");

    assert_eq!(status, InvoiceStatus::Paid);
    assert_eq!(invoice.status, InvoiceStatus::Paid);
    assert_eq!(invoice.paid_sats, 1000);
    assert!(invoice.paid_at.is_some());
}

/// The payments export reports what the wallet received, which can differ
/// from what was credited to the order by a few sats on Lightning. Older
/// payments (no figure kept) fall back to what was credited.
#[tokio::test]
async fn the_amount_the_wallet_received_is_kept_next_to_what_was_credited() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    let sid2 = store_id.clone();
    db.call(move |conn| {
        insert(conn, &new_invoice(&sid, "inv_ln", 1000))?;
        insert(conn, &new_invoice(&sid2, "inv_old", 500))
    })
    .await
    .unwrap();

    // Lightning: 1,000 credited to the order, 996 actually received.
    let mut lightning = obs("inv_ln", "lightning", 1000, Some("vtxo_ln"));
    lightning.received_sats = Some(996);
    let (invoice, _) = db
        .call(move |conn| record_payment(conn, &lightning))
        .await
        .unwrap()
        .expect("payment applied");
    assert_eq!(invoice.paid_sats, 1000, "the order is paid in full");

    // A payment recorded without the wallet's figure.
    db.call(|conn| record_payment(conn, &obs("inv_old", "ark", 500, Some("vtxo_old"))))
        .await
        .unwrap()
        .expect("payment applied");

    let received = db
        .call(move |conn| received_by_invoice(conn, &store_id))
        .await
        .unwrap();
    assert_eq!(received.get("inv_ln"), Some(&996));
    assert_eq!(received.get("inv_old"), Some(&500));
    assert_eq!(received.get("nothing"), None);
}

#[tokio::test]
async fn overpayment_is_marked_overpaid() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let (invoice, status) = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 1500, Some("vtxo_1"))))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(status, InvoiceStatus::Overpaid);
    assert_eq!(invoice.paid_sats, 1500);
}

#[tokio::test]
async fn a_lost_race_is_an_error_and_the_payment_is_recorded_on_the_retry() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();
    // Make the invoice update change nothing, as a lost race would.
    db.call(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER no_update BEFORE UPDATE ON invoices BEGIN SELECT RAISE(IGNORE); END;",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let err = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_1"))))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Unavailable(_)), "{err:?}");
    let rows: i64 = db
        .call(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM payments", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(rows, 0, "the half-done payment must not be left behind");

    // The race is over: the same payment, seen again, is recorded.
    db.call(|conn| {
        conn.execute_batch("DROP TRIGGER no_update;")?;
        Ok(())
    })
    .await
    .unwrap();
    let (invoice, status) = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_1"))))
        .await
        .unwrap()
        .expect("payment applied on the retry");
    assert_eq!(status, InvoiceStatus::Paid);
    assert_eq!(invoice.paid_sats, 1000);
}

#[tokio::test]
async fn an_underpaid_invoice_is_still_the_open_one_for_its_order() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    let mut one = new_invoice(&sid, "inv_1", 1000);
    one.order_id = Some("wc-5".to_string());
    db.call(move |conn| insert(conn, &one)).await.unwrap();
    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 400, Some("vtxo_1"))))
        .await
        .unwrap();
    let sid = store_id.clone();
    let found = db
        .call(move |conn| find_open_by_order_id(conn, &sid, "wc-5"))
        .await
        .unwrap()
        .expect("the part-paid invoice is found");
    assert_eq!(found.id, "inv_1");
    assert_eq!(found.status, InvoiceStatus::Underpaid);
    // Once it is paid in full it is no longer "open".
    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 600, Some("vtxo_2"))))
        .await
        .unwrap();
    let none = db
        .call(move |conn| find_open_by_order_id(conn, &store_id, "wc-5"))
        .await
        .unwrap();
    assert!(none.is_none());
}

#[tokio::test]
async fn a_part_paid_invoice_is_handed_back_only_while_it_still_accepts_a_top_up() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    let mut one = new_invoice(&sid, "inv_1", 1000);
    one.order_id = Some("wc-7".to_string());
    db.call(move |conn| insert(conn, &one)).await.unwrap();
    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 400, Some("vtxo_1"))))
        .await
        .unwrap();
    let find = |db: Db, sid: String| async move {
        db.call(move |conn| find_open_by_order_id(conn, &sid, "wc-7"))
            .await
            .unwrap()
    };
    // Inside the window: handed back.
    assert!(find(db.clone(), store_id.clone()).await.is_some());
    // The first payment is now older than the top-up window (the invoice
    // itself has not expired yet): a retry must not get it back.
    db.call(|conn| {
        conn.execute(
            "UPDATE payments SET detected_at = ?1 WHERE invoice_id = 'inv_1'",
            [now_unix() - TOPUP_WINDOW_SECS - 60],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    assert!(find(db.clone(), store_id.clone()).await.is_none());
}

#[tokio::test]
async fn the_open_invoice_cap_counts_pending_and_underpaid_and_refuses_the_next() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| {
        insert_with_cap(conn, &new_invoice(&sid, "inv_1", 1000), 2, 100)?;
        insert_with_cap(conn, &new_invoice(&sid, "inv_2", 1000), 2, 100)?;
        Ok(())
    })
    .await
    .unwrap();
    // One of the two becomes underpaid: still open, still counted.
    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 400, Some("vtxo_1"))))
        .await
        .unwrap();
    let sid = store_id.clone();
    let err = db
        .call(move |conn| insert_with_cap(conn, &new_invoice(&sid, "inv_3", 1000), 2, 100))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::TooManyRequests(_)), "{err:?}");
    // Paying one in full frees a place.
    db.call(|conn| record_payment(conn, &obs("inv_2", "ark", 1000, Some("vtxo_2"))))
        .await
        .unwrap();
    db.call(move |conn| insert_with_cap(conn, &new_invoice(&store_id, "inv_3", 1000), 2, 100))
        .await
        .unwrap();
}

#[tokio::test]
async fn one_shop_hitting_its_own_cap_does_not_block_another_shop() {
    let (db, store_id) = setup().await;
    let other_id = db
        .call(|conn| Ok(store::create(conn, "Other Shop", None)?.0.id))
        .await
        .unwrap();
    let (a, b) = (store_id.clone(), other_id.clone());
    db.call(move |conn| {
        insert_with_cap(conn, &new_invoice(&a, "inv_a1", 1000), 100, 2)?;
        insert_with_cap(conn, &new_invoice(&a, "inv_a2", 1000), 100, 2)?;
        // The third for the same shop is refused with the shop-specific message...
        let err = insert_with_cap(conn, &new_invoice(&a, "inv_a3", 1000), 100, 2).unwrap_err();
        assert!(
            matches!(&err, AppError::TooManyRequests(m) if m.contains("This shop")),
            "{err:?}"
        );
        // ...while the other shop still has room.
        insert_with_cap(conn, &new_invoice(&b, "inv_b1", 1000), 100, 2)?;
        // The server-wide limit still applies on top.
        let err = insert_with_cap(conn, &new_invoice(&b, "inv_b2", 1000), 3, 2).unwrap_err();
        assert!(
            matches!(&err, AppError::TooManyRequests(m) if m.starts_with("Too many")),
            "{err:?}"
        );
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn underpayment_is_marked_underpaid() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let (invoice, status) = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 400, Some("vtxo_1"))))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(status, InvoiceStatus::Underpaid);
    assert_eq!(invoice.status, InvoiceStatus::Underpaid);
    assert!(invoice.paid_at.is_none());
}

#[tokio::test]
async fn topup_completes_an_underpaid_invoice() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();
    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 400, Some("vtxo_1"))))
        .await
        .unwrap();
    let found = db
        .call(|conn| find_pending_by_address(conn, "ark1qinv_1"))
        .await
        .unwrap();
    assert_eq!(found.map(|i| i.id), Some("inv_1".to_string()));
    let (invoice, status) = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 600, Some("vtxo_2"))))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, InvoiceStatus::Paid);
    assert_eq!(invoice.paid_sats, 1000);
    assert!(invoice.paid_at.is_some());
    assert!(db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 5, Some("vtxo_3"))))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn topup_window_closes_after_the_first_partial_payment() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();
    let first = obs("inv_1", "ark", 400, Some("vtxo_1"));
    let at = first.detected_at;
    db.call(move |conn| record_payment(conn, &first))
        .await
        .unwrap();
    let inside = db
        .call(move |conn| topup_window_closed(conn, "inv_1", at + TOPUP_WINDOW_SECS))
        .await
        .unwrap();
    let outside = db
        .call(move |conn| topup_window_closed(conn, "inv_1", at + TOPUP_WINDOW_SECS + 1))
        .await
        .unwrap();
    assert!(!inside);
    assert!(outside);
}

#[tokio::test]
async fn topup_closes_at_is_none_until_paid_then_first_payment_plus_window() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    let inv = db
        .call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();
    let i2 = inv.clone();
    assert_eq!(
        db.call(move |conn| topup_closes_at(conn, &i2))
            .await
            .unwrap(),
        None
    );
    let first = obs("inv_1", "ark", 400, Some("vtxo_1"));
    let at = first.detected_at;
    db.call(move |conn| record_payment(conn, &first))
        .await
        .unwrap();
    let got = db
        .call(move |conn| topup_closes_at(conn, &inv))
        .await
        .unwrap()
        .unwrap();
    // The window is the first payment + 15 minutes, but never past expiry.
    assert!(got <= at + TOPUP_WINDOW_SECS);
    assert!(got > at);
}

#[tokio::test]
async fn duplicate_vtxo_is_ignored() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_1"))))
        .await
        .unwrap();

    let second = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_1"))))
        .await
        .unwrap();
    assert!(second.is_none(), "duplicate VTXO must not double-credit");
}

#[tokio::test]
async fn payments_on_terminal_invoices_are_ignored() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let sid = store_id.clone();
    db.call(move |conn| cancel(conn, &sid, "inv_1"))
        .await
        .unwrap();

    let result = db
        .call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_9"))))
        .await
        .unwrap();
    assert!(result.is_none());
}

#[tokio::test]
async fn lazy_expiry_flips_pending_invoice() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| {
        let mut inv = new_invoice(&sid, "inv_1", 1000);
        inv.expires_at = now_unix() - 1;
        insert(conn, &inv)
    })
    .await
    .unwrap();

    let invoice = db
        .call(|conn| expire_if_due(conn, "inv_1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(invoice.status, InvoiceStatus::Expired);
}

#[tokio::test]
async fn find_pending_by_address_matches_ark_only_and_never_an_empty_address() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let by_ark = db
        .call(|conn| find_pending_by_address(conn, "ark1qinv_1"))
        .await
        .unwrap();
    assert_eq!(by_ark.map(|i| i.id), Some("inv_1".to_string()));

    // On-chain addresses are no longer a way to pay, so nothing matches one.
    let by_chain = db
        .call(|conn| find_pending_by_address(conn, "bc1qinv_1"))
        .await
        .unwrap();
    assert!(by_chain.is_none());

    // Invoices store an empty on-chain address now; "" must never match an order.
    let by_empty = db
        .call(|conn| find_pending_by_address(conn, ""))
        .await
        .unwrap();
    assert!(by_empty.is_none());

    let missing = db
        .call(|conn| find_pending_by_address(conn, "ark1qunknown"))
        .await
        .unwrap();
    assert!(missing.is_none());
}

#[tokio::test]
async fn open_invoice_is_found_by_order_id_until_it_closes() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();

    let sid = store_id.clone();
    let hit = db
        .call(move |conn| find_open_by_order_id(conn, &sid, "wc-1234"))
        .await
        .unwrap();
    assert_eq!(hit.map(|i| i.id), Some("inv_1".to_string()));

    // Other stores and other orders never match.
    assert!(db
        .call(|conn| find_open_by_order_id(conn, "other-store", "wc-1234"))
        .await
        .unwrap()
        .is_none());

    // A cancelled invoice is not "open": a retry must mint a new one.
    let sid = store_id.clone();
    db.call(move |conn| cancel(conn, &sid, "inv_1"))
        .await
        .unwrap();
    assert!(db
        .call(move |conn| find_open_by_order_id(conn, &store_id, "wc-1234"))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn payment_to_an_expired_invoice_is_recorded_as_unmatched_once() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| {
        let mut inv = new_invoice(&sid, "inv_1", 1000);
        inv.expires_at = now_unix() - 1;
        insert(conn, &inv)?;
        expire_if_due(conn, "inv_1")?;
        Ok(())
    })
    .await
    .unwrap();

    let first = db
        .call(|conn| {
            record_unmatched(
                conn,
                &UnmatchedInput {
                    address: "ark1qinv_1",
                    rail: "ark",
                    amount_sats: 1000,
                    vtxo_id: Some("vtxo_late"),
                    txid: None,
                    detected_at: 5,
                    reason_override: None,
                },
            )
        })
        .await
        .unwrap();
    assert!(first, "first sighting writes an audit row");
    let again = db
        .call(|conn| {
            record_unmatched(
                conn,
                &UnmatchedInput {
                    address: "ark1qinv_1",
                    rail: "ark",
                    amount_sats: 1000,
                    vtxo_id: Some("vtxo_late"),
                    txid: None,
                    detected_at: 5,
                    reason_override: None,
                },
            )
        })
        .await
        .unwrap();
    assert!(!again, "re-delivery must not duplicate the row");

    // Money at an address of no invoice is recorded once, with no invoice.
    let unknown = db
        .call(|conn| {
            record_unmatched(
                conn,
                &UnmatchedInput {
                    address: "ark1qnobody",
                    rail: "ark",
                    amount_sats: 1,
                    vtxo_id: Some("v2"),
                    txid: None,
                    detected_at: 5,
                    reason_override: None,
                },
            )
        })
        .await
        .unwrap();
    assert!(unknown, "money from elsewhere is written down");
    let (inv, reason, handled) = db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT invoice_id, reason, resolved_at IS NOT NULL FROM unmatched_payments
                  WHERE address = 'ark1qnobody'",
                [],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )?)
        })
        .await
        .unwrap();
    assert_eq!(
        (inv, reason.as_str(), handled),
        (None, "unknown_address", false)
    );
    // The emergency fee address is named, and needs nothing from the owner.
    let fees = db
        .call(|conn| {
            remember_own_address(conn, "bc1qfees", "exit_fees")?;
            let input = |txid| UnmatchedInput {
                address: "bc1qfees",
                rail: "onchain",
                amount_sats: 6000,
                vtxo_id: None,
                txid,
                detected_at: 6,
                reason_override: None,
            };
            let first = record_unmatched(conn, &input(Some("tx_fee")))?;
            let again = record_unmatched(conn, &input(Some("tx_fee")))?;
            // No dedupe key: not written (it would repeat every check).
            let keyless = record_unmatched(conn, &input(None))?;
            let row: (String, bool) = conn.query_row(
                "SELECT reason, resolved_at IS NOT NULL FROM unmatched_payments WHERE txid = 'tx_fee'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok((first, again, keyless, row))
        })
        .await
        .unwrap();
    assert_eq!(fees, (true, false, false, ("exit_fees".to_string(), true)));
}

#[tokio::test]
async fn redelivered_credited_payment_is_not_reported_as_unmatched() {
    // Regression: the watcher re-reads wallet history (barkd's
    // /wallet/history has no `since` filter, and the cursor is
    // inclusive), so a payment that already PAID an invoice is seen
    // again on later ticks. By then the invoice is no longer pending, and
    // `record_unmatched` used to log it as a "late payment".
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| insert(conn, &new_invoice(&sid, "inv_1", 1000)))
        .await
        .unwrap();
    db.call(|conn| record_payment(conn, &obs("inv_1", "ark", 1000, Some("vtxo_1"))))
        .await
        .unwrap()
        .expect("credited");

    let reported = db
        .call(|conn| {
            record_unmatched(
                conn,
                &UnmatchedInput {
                    address: "ark1qinv_1",
                    rail: "ark",
                    amount_sats: 1000,
                    vtxo_id: Some("vtxo_1"),
                    txid: None,
                    detected_at: now_unix(),
                    reason_override: None,
                },
            )
        })
        .await
        .unwrap();
    assert!(!reported, "an already-credited payment is not unmatched");
    let rows: i64 = db
        .call(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM unmatched_payments", [], |r| r.get(0))?)
        })
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn list_filters_by_status() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| {
        insert(conn, &new_invoice(&sid, "inv_1", 1000))?;
        insert(conn, &new_invoice(&sid, "inv_2", 2000))?;
        cancel(conn, &sid, "inv_2")?;
        Ok(())
    })
    .await
    .unwrap();

    let pending = db
        .call(move |conn| list(conn, &store_id, Some(InvoiceStatus::Pending), None, 50, 0))
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, "inv_1");
}

#[tokio::test]
async fn list_pages_without_gaps_or_repeats_and_export_has_everything() {
    let (db, store_id) = setup().await;
    let sid = store_id.clone();
    db.call(move |conn| {
        for i in 0..25 {
            insert(conn, &new_invoice(&sid, &format!("inv_{i:02}"), 1000 + i))?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let sid = store_id.clone();
    let (p1, p2, p3, p4, all) = db
        .call(move |conn| {
            Ok((
                list(conn, &sid, None, None, 10, 0)?,
                list(conn, &sid, None, None, 10, 10)?,
                list(conn, &sid, None, None, 10, 20)?,
                list(conn, &sid, None, None, 10, 30)?,
                export_all(conn, &sid)?,
            ))
        })
        .await
        .unwrap();
    assert_eq!((p1.len(), p2.len(), p3.len(), p4.len()), (10, 10, 5, 0));
    let mut ids: Vec<String> = p1
        .iter()
        .chain(&p2)
        .chain(&p3)
        .map(|i| i.id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 25, "no row repeated or missed across pages");
    assert_eq!(all.len(), 25);
    // A negative offset is treated as the first page.
    let sid = store_id.clone();
    let neg = db
        .call(move |conn| list(conn, &sid, None, None, 10, -5))
        .await
        .unwrap();
    assert_eq!(neg.len(), 10);
}
