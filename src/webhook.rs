//! Webhook verification and payloads.
//!
//! The server POSTs JSON to your callback URL with
//! `X-Webhook-Signature: sha256=<hex HMAC-SHA256(raw body, secret)>`.
//! Answer 2xx once handled; otherwise it retries 3 times.
//!
//! Handling rules from the API docs:
//! * Key everything by `order_id` and apply each order once: you can receive
//!   both the `/confirm` response and a webhook for the same result.
//! * `order.adjusted` is informational. Credit on `order.completed`, using its
//!   (latest) `amount_thl`.
//! * An order already reported as `cancelled`/`rejected` can later arrive as
//!   `order.completed` with `reopened: true`. Your state machine must accept
//!   that transition, or your books will disagree with the wallet.
//!
//! ```
//! # let secret = b"whsec";
//! # let raw_body = br#"{"event":"order.completed","order":{"orderId":"1","type":"buy","status":"completed"}}"#;
//! # let header = thlcoin::webhook::sign(secret, raw_body);
//! let event = thlcoin::webhook::parse(secret, raw_body, Some(&header))?;
//! if event.is_credit() {
//!     // credit event.order.amount_thl to event.order.order_id, once
//! }
//! # Ok::<(), thlcoin::webhook::WebhookError>(())
//! ```

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Sha256;

use crate::{ErrorCode, OrderStatus, WebhookEventType};

/// Header carrying the signature.
pub const SIGNATURE_HEADER: &str = "X-Webhook-Signature";
/// Header carrying the event name.
pub const EVENT_HEADER: &str = "X-Webhook-Event";

type HmacSha256 = Hmac<Sha256>;

/// Why a webhook was refused.
#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    #[error("missing {SIGNATURE_HEADER} header")]
    MissingSignature,
    #[error("webhook signature does not match")]
    BadSignature,
    #[error("invalid webhook payload: {0}")]
    Payload(#[from] serde_json::Error),
}

/// Computes the header value for `body`: `sha256=<lowercase hex>`.
pub fn sign(secret: &[u8], body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// Checks `X-Webhook-Signature` against the **raw** request body, in
/// constant time. Do not re-serialize the JSON before checking.
pub fn verify_signature(secret: &[u8], body: &[u8], signature_header: &str) -> bool {
    let sig = signature_header.trim();
    let hex_part = sig.strip_prefix("sha256=").unwrap_or(sig);
    let Ok(expected) = hex::decode(hex_part) else {
        return false;
    };
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

/// Verifies the signature, then parses the payload.
pub fn parse(
    secret: &[u8],
    body: &[u8],
    signature_header: Option<&str>,
) -> Result<WebhookEvent, WebhookError> {
    let header = signature_header.ok_or(WebhookError::MissingSignature)?;
    if !verify_signature(secret, body, header) {
        return Err(WebhookError::BadSignature);
    }
    Ok(serde_json::from_slice(body)?)
}

/// A webhook delivery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookEvent {
    pub event: WebhookEventType,
    #[serde(default)]
    pub sent_at: Option<DateTime<Utc>>,
    pub order: WebhookOrder,
}

impl WebhookEvent {
    /// `true` when a **buy** order completed: THL was credited to your wallet,
    /// so credit your customer, once per `order_id`.
    ///
    /// A completed sell also arrives as `order.completed` but is a withdrawal
    /// paid out, so this is `false` for it. It is also `false` when the payload
    /// has no `type`: look the order up with
    /// [`Client::find_order`](crate::Client::find_order) before crediting.
    pub fn is_credit(&self) -> bool {
        self.event == WebhookEventType::OrderCompleted
            && self.order.order_type.as_deref() == Some("buy")
    }
}

/// The `order` object of a webhook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookOrder {
    pub order_id: String,
    /// `"buy"` or `"sell"`.
    #[serde(rename = "type", default)]
    pub order_type: Option<String>,
    pub status: OrderStatus,
    #[serde(default)]
    pub amount_thl: Option<Decimal>,
    #[serde(default)]
    pub receive_thl: Option<Decimal>,
    #[serde(default)]
    pub fee_thl: Option<Decimal>,
    #[serde(default)]
    pub amount_thb: Option<Decimal>,
    #[serde(default)]
    pub counterparty: Option<String>,
    /// The `refer_id` you sent when opening the order.
    #[serde(rename = "refer_id", default)]
    pub refer_id: Option<String>,
    /// `order.adjusted`: amount before the admin adjustment.
    #[serde(default)]
    pub original_amount_thl: Option<Decimal>,
    #[serde(default)]
    pub original_amount_thb: Option<Decimal>,
    /// The order had already been reported as final (see `reopened_from`)
    /// and has now really completed. Accept it.
    #[serde(default)]
    pub reopened: bool,
    /// The earlier final event, e.g. `"order.cancelled"`.
    #[serde(rename = "reopened_from", default)]
    pub reopened_from: Option<WebhookEventType>,
    /// `order.cancelled`: Thai text you can show the customer.
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(rename = "reason_code", default)]
    pub reason_code: Option<ErrorCode>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify() {
        let body = br#"{"a":1}"#;
        let sig = sign(b"secret", body);
        assert!(sig.starts_with("sha256="));
        assert!(verify_signature(b"secret", body, &sig));
        assert!(verify_signature(
            b"secret",
            body,
            &sig.to_uppercase().replace("SHA256=", "sha256=")
        ));
        assert!(!verify_signature(b"other", body, &sig));
        assert!(!verify_signature(b"secret", br#"{"a":2}"#, &sig));
        assert!(!verify_signature(b"secret", body, "sha256=zz"));
        assert!(!verify_signature(b"secret", body, ""));
    }
}
