//! Webhook payloads from the API docs.

use rust_decimal::dec;
use serde_json::json;
use thlcoin::{
    ErrorCode, OrderStatus, WebhookEventType,
    webhook::{self, WebhookError},
};

const SECRET: &[u8] = b"whsec_test";

fn signed(v: serde_json::Value) -> (Vec<u8>, String) {
    let body = serde_json::to_vec(&v).unwrap();
    let sig = webhook::sign(SECRET, &body);
    (body, sig)
}

#[test]
fn completed() {
    let (body, sig) = signed(json!({
        "event": "order.completed",
        "sentAt": "2026-05-26T12:00:00.000Z",
        "order": {
            "orderId": "6523abc", "type": "buy", "status": "completed",
            "amountThl": 100, "receiveThl": 99, "feeThl": 1, "amountThb": 100,
            "counterparty": "staker01", "refer_id": "your-ref-001"
        }
    }));
    let e = webhook::parse(SECRET, &body, Some(&sig)).unwrap();
    assert!(e.is_credit());
    assert_eq!(e.order.status, OrderStatus::Completed);
    assert_eq!(e.order.receive_thl, Some(dec!(99)));
    assert_eq!(e.order.refer_id.as_deref(), Some("your-ref-001"));
    assert!(!e.order.reopened);
}

#[test]
fn adjusted() {
    let (body, sig) = signed(json!({
        "event": "order.adjusted",
        "sentAt": "2026-05-26T12:00:00.000Z",
        "order": {
            "orderId": "6523abc", "type": "buy", "status": "completed",
            "amountThl": 200, "receiveThl": 196.4, "feeThl": 3.6, "amountThb": 200,
            "counterparty": "staker01", "refer_id": "your-ref-001",
            "originalAmountThl": 300, "originalAmountThb": 300
        }
    }));
    let e = webhook::parse(SECRET, &body, Some(&sig)).unwrap();
    assert_eq!(e.event, WebhookEventType::OrderAdjusted);
    assert!(!e.is_credit());
    assert_eq!(e.order.amount_thl, Some(dec!(200)));
    assert_eq!(e.order.original_amount_thl, Some(dec!(300)));
    assert_eq!(e.order.receive_thl, Some(dec!(196.4)));
}

#[test]
fn cancelled_with_reason() {
    let (body, sig) = signed(json!({
        "event": "order.cancelled",
        "order": {
            "orderId": "x", "status": "cancelled", "refer_id": "your-ref-001",
            "reason": "เลขบัญชีผู้โอนไม่ตรงกับที่ร้านค้าแจ้ง (สลิป: 5431 · ร้านค้าแจ้ง: 5432)",
            "reason_code": "SENDER_ACCOUNT_MISMATCH"
        }
    }));
    let e = webhook::parse(SECRET, &body, Some(&sig)).unwrap();
    assert_eq!(e.event, WebhookEventType::OrderCancelled);
    assert_eq!(e.order.reason_code, Some(ErrorCode::SenderAccountMismatch));
    assert!(e.order.reason.unwrap().contains("5431"));
}

#[test]
fn reopened_completion() {
    let (body, sig) = signed(json!({
        "event": "order.completed",
        "order": {
            "orderId": "x", "type": "buy", "status": "completed", "refer_id": "your-ref-001",
            "amountThl": 200, "receiveThl": 196.6,
            "reopened": true, "reopened_from": "order.cancelled"
        }
    }));
    let e = webhook::parse(SECRET, &body, Some(&sig)).unwrap();
    assert!(e.is_credit());
    assert!(e.order.reopened);
    assert_eq!(
        e.order.reopened_from,
        Some(WebhookEventType::OrderCancelled)
    );
}

#[test]
fn only_completed_buys_are_credits() {
    let is_credit = |event: &str, order_type: Option<&str>| {
        let mut order = json!({ "orderId": "x", "status": "completed", "amountThl": 100 });
        if let Some(t) = order_type {
            order["type"] = json!(t);
        }
        let (body, sig) = signed(json!({ "event": event, "order": order }));
        webhook::parse(SECRET, &body, Some(&sig))
            .unwrap()
            .is_credit()
    };
    assert!(is_credit("order.completed", Some("buy")));
    // A completed sell is a withdrawal paid out, not a deposit.
    assert!(!is_credit("order.completed", Some("sell")));
    // Unknown type: never assume a deposit.
    assert!(!is_credit("order.completed", None));
    for event in [
        "order.verifying",
        "order.rejected",
        "order.cancelled",
        "order.adjusted",
    ] {
        assert!(!is_credit(event, Some("buy")), "{event}");
    }
}

#[test]
fn rejects_bad_or_missing_signature() {
    let (body, sig) =
        signed(json!({"event": "order.rejected", "order": {"orderId": "x", "status": "rejected"}}));
    assert!(matches!(
        webhook::parse(SECRET, &body, None),
        Err(WebhookError::MissingSignature)
    ));
    assert!(matches!(
        webhook::parse(b"wrong", &body, Some(&sig)),
        Err(WebhookError::BadSignature)
    ));
    let mut tampered = body.clone();
    tampered.push(b' ');
    assert!(matches!(
        webhook::parse(SECRET, &tampered, Some(&sig)),
        Err(WebhookError::BadSignature)
    ));
}

#[test]
fn matches_node_reference_signature() {
    // crypto.createHmac("sha256", "whsec_test").update('{"event":"order.completed"}').digest("hex")
    let body = br#"{"event":"order.completed"}"#;
    let expected = "sha256=803b88f8207f55ffc4fd5872aebb3be4f41c1ddee3667f32fe01966d41e1a94a";
    assert_eq!(webhook::sign(SECRET, body), expected);
    assert!(webhook::verify_signature(SECRET, body, expected));
}
