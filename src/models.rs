use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Invoice lifecycle.
///
/// ```text
/// pending → paid | underpaid | overpaid | expired | cancelled
/// underpaid → paid | underpaid | overpaid | expired
/// ```
///
/// All other states are terminal. An underpaid invoice keeps accepting
/// payments (a top-up) for a short window after the first partial payment
/// (`invoice::TOPUP_WINDOW_SECS`) and never past its own expiry; the
/// watcher parks anything later in unmatched payments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceStatus {
    Pending,
    Paid,
    Underpaid,
    Overpaid,
    Expired,
    Cancelled,
}

impl InvoiceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            InvoiceStatus::Pending => "pending",
            InvoiceStatus::Paid => "paid",
            InvoiceStatus::Underpaid => "underpaid",
            InvoiceStatus::Overpaid => "overpaid",
            InvoiceStatus::Expired => "expired",
            InvoiceStatus::Cancelled => "cancelled",
        }
    }

    /// True when no further transition is possible.
    pub fn is_terminal(self) -> bool {
        !matches!(self, InvoiceStatus::Pending | InvoiceStatus::Underpaid)
    }

    /// True when the invoice is settled from the merchant's point of view.
    pub fn is_settled(self) -> bool {
        matches!(self, InvoiceStatus::Paid | InvoiceStatus::Overpaid)
    }

    pub fn can_transition_to(self, next: InvoiceStatus) -> bool {
        // The table of allowed changes lives in `credit_rule`, where the prover checks it.
        use crate::credit_rule::Status;
        Status::from(self).can_transition_to(Status::from(next))
    }
}

/// `InvoiceStatus` and the rule's own `Status` are the same six states. Both conversions
/// list every state, so adding one to either without the other fails to compile.
impl From<InvoiceStatus> for crate::credit_rule::Status {
    fn from(s: InvoiceStatus) -> Self {
        match s {
            InvoiceStatus::Pending => Self::Pending,
            InvoiceStatus::Paid => Self::Paid,
            InvoiceStatus::Underpaid => Self::Underpaid,
            InvoiceStatus::Overpaid => Self::Overpaid,
            InvoiceStatus::Expired => Self::Expired,
            InvoiceStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<crate::credit_rule::Status> for InvoiceStatus {
    fn from(s: crate::credit_rule::Status) -> Self {
        use crate::credit_rule::Status;
        match s {
            Status::Pending => InvoiceStatus::Pending,
            Status::Paid => InvoiceStatus::Paid,
            Status::Underpaid => InvoiceStatus::Underpaid,
            Status::Overpaid => InvoiceStatus::Overpaid,
            Status::Expired => InvoiceStatus::Expired,
            Status::Cancelled => InvoiceStatus::Cancelled,
        }
    }
}

impl fmt::Display for InvoiceStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown invoice status: {0}")]
pub struct UnknownInvoiceStatus(pub String);

impl FromStr for InvoiceStatus {
    type Err = UnknownInvoiceStatus;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "pending" => Ok(InvoiceStatus::Pending),
            "paid" => Ok(InvoiceStatus::Paid),
            "underpaid" => Ok(InvoiceStatus::Underpaid),
            "overpaid" => Ok(InvoiceStatus::Overpaid),
            "expired" => Ok(InvoiceStatus::Expired),
            "cancelled" => Ok(InvoiceStatus::Cancelled),
            other => Err(UnknownInvoiceStatus(other.to_string())),
        }
    }
}

/// Payment rail a payment arrived on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rail {
    Ark,
    /// Not a way to pay an EBP invoice. Kept so money that still arrives on-chain
    /// (and old payment records) can be read and shown to the merchant.
    Onchain,
    Lightning,
}

impl Rail {
    pub fn as_str(self) -> &'static str {
        match self {
            Rail::Ark => "ark",
            Rail::Onchain => "onchain",
            Rail::Lightning => "lightning",
        }
    }
}

impl FromStr for Rail {
    type Err = UnknownInvoiceStatus;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ark" => Ok(Rail::Ark),
            "onchain" => Ok(Rail::Onchain),
            "lightning" => Ok(Rail::Lightning),
            other => Err(UnknownInvoiceStatus(other.to_string())),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Store {
    pub id: String,
    pub name: String,
    pub webhook_url: Option<String>,
    pub webhook_secret_hash: Option<String>,
    /// CIPHERTEXT (`enc:v1:…`, see secrets.rs). Decrypt with
    /// `store::webhook_secret_plain`. Never logged.
    pub webhook_secret: Option<String>,
    pub policy_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct Invoice {
    pub id: String,
    pub store_id: String,
    pub order_id: Option<String>,
    pub status: InvoiceStatus,
    pub amount_sats: i64,
    pub fiat_currency: Option<String>,
    pub fiat_amount: Option<String>,
    pub rate: Option<String>,
    pub rate_source: Option<String>,
    pub rate_locked_at: Option<i64>,
    pub ark_address: String,
    pub expires_at: i64,
    pub paid_at: Option<i64>,
    pub paid_sats: i64,
    pub confs_required: i64,
    pub metadata_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct Payment {
    pub id: String,
    pub invoice_id: String,
    pub rail: Rail,
    pub amount_sats: i64,
    pub vtxo_id: Option<String>,
    pub txid: Option<String>,
    pub detected_at: i64,
    pub confirmed_at: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_can_reach_every_outcome() {
        use InvoiceStatus::*;
        for next in [Paid, Underpaid, Overpaid, Expired, Cancelled] {
            assert!(
                Pending.can_transition_to(next),
                "pending should reach {next}"
            );
        }
    }

    #[test]
    fn underpaid_accepts_topups_or_expires() {
        use InvoiceStatus::*;
        assert!(Underpaid.can_transition_to(Expired));
        assert!(Underpaid.can_transition_to(Paid));
        assert!(Underpaid.can_transition_to(Overpaid));
        assert!(Underpaid.can_transition_to(Underpaid));
        assert!(!Underpaid.can_transition_to(Pending));
        assert!(!Underpaid.can_transition_to(Cancelled));
    }

    #[test]
    fn terminal_states_are_terminal() {
        use InvoiceStatus::*;
        for terminal in [Paid, Overpaid, Expired, Cancelled] {
            assert!(terminal.is_terminal());
            for next in [Pending, Paid, Underpaid, Overpaid, Expired, Cancelled] {
                // The one exception: an expired invoice completes when the
                // whole amount arrives late on an instant rail.
                if terminal == Expired && matches!(next, Paid | Overpaid) {
                    continue;
                }
                assert!(
                    !terminal.can_transition_to(next),
                    "{terminal} must not reach {next}"
                );
            }
        }
        assert!(Expired.can_transition_to(Paid));
        assert!(Expired.can_transition_to(Overpaid));
        assert!(!Expired.can_transition_to(Underpaid));
        assert!(!Pending.is_terminal());
        assert!(!Underpaid.is_terminal());
    }

    #[test]
    fn status_string_roundtrip() {
        for status in [
            InvoiceStatus::Pending,
            InvoiceStatus::Paid,
            InvoiceStatus::Underpaid,
            InvoiceStatus::Overpaid,
            InvoiceStatus::Expired,
            InvoiceStatus::Cancelled,
        ] {
            assert_eq!(status.as_str().parse::<InvoiceStatus>().unwrap(), status);
        }
        assert!("bogus".parse::<InvoiceStatus>().is_err());
    }

    #[test]
    fn settled_only_for_paid_and_overpaid() {
        assert!(InvoiceStatus::Paid.is_settled());
        assert!(InvoiceStatus::Overpaid.is_settled());
        assert!(!InvoiceStatus::Underpaid.is_settled());
        assert!(!InvoiceStatus::Pending.is_settled());
    }

    #[test]
    fn rail_roundtrip() {
        for rail in [Rail::Ark, Rail::Onchain, Rail::Lightning] {
            assert_eq!(rail.as_str().parse::<Rail>().unwrap(), rail);
        }
    }
}
