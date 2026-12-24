//! Every documented endpoint against a mock server, using the payloads from
//! the API docs.

use rust_decimal::dec;
use serde_json::json;
use thlcoin::{
    BuyRequest, Client, ConfirmOutcome, Error, ErrorCode, ListOrders, OrderStatus, SellRequest,
    Slip,
};
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param, query_param_is_missing},
};

const KEY: &str = "sk_web_abc123_xxxxxxxxxxxx";

async fn setup() -> (MockServer, Client) {
    let server = MockServer::start().await;
    let client = Client::new(&server.uri(), KEY).unwrap();
    (server, client)
}

fn ok(body: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn auth() -> wiremock::matchers::HeaderExactMatcher {
    header("authorization", format!("Bearer {KEY}").as_str())
}

fn jpeg() -> Slip {
    Slip::from_bytes(vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3], "slip.jpg").unwrap()
}

// ── Step 1: wallet / fees / banks ────────────────────────────────────────

#[tokio::test]
async fn wallet_keeps_exact_decimals() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/wallet"))
        .and(auth())
        .respond_with(ok(json!({
            "username": "user01",
            "balanceThl": 1500.50,
            "balanceUsdt": 12.345678,
            "usdtAddress": "0xabc",
            "updatedAt": "2026-04-17T10:00:00Z"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let w = client.wallet().await.unwrap();
    assert_eq!(w.username, "user01");
    assert_eq!(w.balance_thl, dec!(1500.50));
    assert_eq!(w.balance_usdt, Some(dec!(12.345678)));
    assert_eq!(
        w.updated_at.unwrap().to_rfc3339(),
        "2026-04-17T10:00:00+00:00"
    );
}

#[tokio::test]
async fn wallet_with_unreadable_chain() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/wallet"))
        .respond_with(ok(
            json!({"username": "u", "balanceThl": 0, "balanceUsdt": null, "usdtAddress": null}),
        ))
        .mount(&server)
        .await;
    let w = client.wallet().await.unwrap();
    assert_eq!(w.balance_usdt, None);
    assert_eq!(w.usdt_address, None);
}

#[tokio::test]
async fn fees() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/fees"))
        .and(auth())
        .respond_with(ok(json!({
            "buyFeePercent": 1, "stakerBuyCommissionPercent": 0, "sellFeePercent": 1,
            "swapRate": 35, "swapFeePercent": 1
        })))
        .mount(&server)
        .await;
    let f = client.fees().await.unwrap();
    assert_eq!(f.buy_fee_percent, Some(dec!(1)));
    assert_eq!(f.swap_rate, Some(dec!(35)));
}

#[tokio::test]
async fn banks_sorted() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/banks"))
        .respond_with(ok(json!({"banks": [
            { "code": "SCB", "nameTh": "ไทยพาณิชย์", "nameEn": "Siam Commercial Bank", "enabled": true, "sortOrder": 2 },
            { "code": "KBANK", "nameTh": "กสิกรไทย", "nameEn": "Kasikorn Bank", "enabled": true, "sortOrder": 1 }
        ]})))
        .mount(&server)
        .await;
    let banks = client.banks().await.unwrap();
    assert_eq!(
        banks.iter().map(|b| b.code.as_str()).collect::<Vec<_>>(),
        ["KBANK", "SCB"]
    );
    assert_eq!(banks[0].name_th.as_deref(), Some("กสิกรไทย"));
}

// ── Errors ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn unauthorized_and_non_json_errors() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/wallet"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"message": "Invalid API key"})),
        )
        .mount(&server)
        .await;
    Mock::given(path("/api/v2/fees"))
        .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
        .mount(&server)
        .await;

    let e = client.wallet().await.unwrap_err();
    assert!(e.is_unauthorized());
    assert!(e.code().is_none());
    assert!(e.to_string().contains("Invalid API key"));

    let e = client.fees().await.unwrap_err();
    let Error::Api(api) = e else { panic!("{e:?}") };
    assert_eq!(api.status.as_u16(), 502);
    assert_eq!(api.message, "Bad Gateway");
}

#[tokio::test]
async fn decode_error_keeps_body() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/wallet"))
        .respond_with(ok(json!({"nope": 1})))
        .mount(&server)
        .await;
    let e = client.wallet().await.unwrap_err();
    assert!(
        matches!(&e, Error::Decode { body, .. } if body.contains("nope")),
        "{e:?}"
    );
}

// ── Step 2: buy ──────────────────────────────────────────────────────────

fn buy_created() -> serde_json::Value {
    json!({
        "message": "Buy order created — transfer money to the bank account shown",
        "orderId": "6523abc",
        "refer_id": "your-ref-001",
        "amountThb": 100, "amountThl": 100, "feePercent": 1, "feeThl": 1, "receiveThl": 99,
        "bank": {
            "name": "SCB", "accountNumber": "1234567890", "accountName": "John Doe",
            "qrUrl": "https://x/api/bank-qr/3f9c"
        },
        "sender": { "bank": "KBANK", "accountNumber": "9876543210" },
        "nextStep": "After transferring, call POST /api/v2/orders/{orderId}/confirm",
        "embedUrl": "https://x/embed/thb/web/6523abc?t=1"
    })
}

#[tokio::test]
async fn create_buy_sends_documented_body() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/buy"))
        .and(auth())
        .and(header("content-type", "application/json"))
        .and(body_json(json!({
            "amountThl": 100, "refer_id": "your-ref-001", "senderBank": "KBANK", "senderAccount": "9876543210"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(buy_created()))
        .expect(1)
        .mount(&server)
        .await;

    let req = BuyRequest::new(dec!(100))
        .refer_id("your-ref-001")
        .sender("KBANK", "9876543210");
    let o = client.create_buy(&req).await.unwrap();
    assert_eq!(o.order_id, "6523abc");
    assert_eq!(o.amount_thb, dec!(100));
    assert_eq!(o.receive_thl, Some(dec!(99)));
    assert_eq!(o.bank.account_number.as_deref(), Some("1234567890"));
    assert_eq!(o.bank.qr_url.as_deref(), Some("https://x/api/bank-qr/3f9c"));
    assert_eq!(o.sender.unwrap().bank.as_deref(), Some("KBANK"));
    assert!(o.embed_url.is_some());
}

#[tokio::test]
async fn create_buy_minimal_body_and_fractional_amount() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/buy"))
        .and(body_json(json!({ "amountThl": 150.25 })))
        .respond_with(ok(buy_created()))
        .expect(1)
        .mount(&server)
        .await;
    client
        .create_buy(&BuyRequest::new(dec!(150.25)))
        .await
        .unwrap();
}

#[tokio::test]
async fn create_buy_error_codes() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/buy"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": "This order would exceed your account's daily volume limit — try a smaller amount or contact admin",
            "code": "VOLUME_CAP_EXCEEDED"
        })))
        .mount(&server)
        .await;
    let e = client
        .create_buy(&BuyRequest::new(dec!(100)))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(&ErrorCode::VolumeCapExceeded));
    assert_eq!(e.status().unwrap().as_u16(), 400);
}

#[tokio::test]
async fn create_buy_sender_required() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/buy"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": "'senderBank' and 'senderAccount' are required for buy orders on this account",
            "code": "SENDER_REQUIRED"
        })))
        .mount(&server)
        .await;
    let e = client
        .create_buy(&BuyRequest::new(dec!(100)))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(&ErrorCode::SenderRequired));
    assert_eq!(e.code().unwrap().as_str(), "SENDER_REQUIRED");
}

#[tokio::test]
async fn create_buy_local_validation() {
    let (server, client) = setup().await;
    let bad = [
        BuyRequest::new(dec!(0)),
        BuyRequest::new(dec!(-5)),
        BuyRequest {
            sender_bank: Some("KBANK".into()),
            ..BuyRequest::new(dec!(1))
        },
        BuyRequest::new(dec!(1)).refer_id("x".repeat(129)),
        BuyRequest::new(dec!(1)).sender("KBANK", "1".repeat(65)),
    ];
    for req in bad {
        assert!(
            matches!(client.create_buy(&req).await, Err(Error::InvalidRequest(_))),
            "{req:?}"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

fn count_slip_parts(req: &Request) -> usize {
    String::from_utf8_lossy(&req.body)
        .matches("name=\"slip\"")
        .count()
}

#[tokio::test]
async fn confirm_uploads_multiple_slips_as_multipart() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/orders/6523abc/confirm"))
        .and(auth())
        .and(|r: &Request| {
            r.headers
                .get("content-type")
                .is_some_and(|v| v.to_str().unwrap().starts_with("multipart/form-data"))
                && count_slip_parts(r) == 3
                && String::from_utf8_lossy(&r.body).contains("Content-Type: image/jpeg")
        })
        .respond_with(ok(json!({
            "message": "Slips verified (3) — total amount matches; THL credited to your wallet",
            "slipUrls": ["/a", "/b", "/c"],
            "verified": true,
            "slipCount": 3,
            "slipAmountTotal": 300,
            "checks": { "amountMatch": true, "accountMatch": true, "notDuplicate": true },
            "amountThl": 300, "feePercent": 1.8, "feeThl": 5.4, "receiveThl": 294.6,
            "transRefs": ["REF1", "REF2", "REF3"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let r = client
        .confirm_order("6523abc", vec![jpeg(), jpeg(), jpeg()])
        .await
        .unwrap();
    assert_eq!(r.outcome(), ConfirmOutcome::Verified);
    assert_eq!(r.http_status, 200);
    assert_eq!(r.receive_thl, Some(dec!(294.6)));
    assert_eq!(r.all_slip_urls(), ["/a", "/b", "/c"]);
    assert_eq!(r.trans_refs.len(), 3);
}

#[tokio::test]
async fn confirm_single_slip_verified() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/orders/o1/confirm"))
        .and(|r: &Request| count_slip_parts(r) == 1)
        .respond_with(ok(json!({
            "message": "Slip verified — amount and account match; THL credited to your wallet",
            "slipUrl": "/uploads/slips/o1.jpg",
            "verified": true,
            "checks": { "amountMatch": true, "accountMatch": true, "notDuplicate": true },
            "amountThl": 100, "feePercent": 1, "feeThl": 1, "receiveThl": 99,
            "transRef": "XXXXXX",
            "slipDateTime": "2026-06-09T11:44:00.000Z"
        })))
        .mount(&server)
        .await;
    let r = client.confirm_order("o1", vec![jpeg()]).await.unwrap();
    assert_eq!(r.outcome(), ConfirmOutcome::Verified);
    assert_eq!(r.all_slip_urls(), ["/uploads/slips/o1.jpg"]);
    assert_eq!(r.trans_ref.as_deref(), Some("XXXXXX"));
    assert!(r.slip_date_time.is_some());
}

#[tokio::test]
async fn confirm_slip_verdicts_on_400_are_ok() {
    let cases = [
        (
            400,
            json!({
                "message": "Slip verification failed — see error_code / error_message",
                "slipUrl": "/s.jpg", "verified": false,
                "checks": { "amountMatch": false, "accountMatch": true, "notDuplicate": true },
                "slipAmount": 99, "slipReceiverAccount": "1234567890",
                "slipDateTime": "2026-06-09T11:44:00.000Z",
                "error_code": "AMOUNT_MISMATCH",
                "error_message": "ยอดเงินไม่ตรง (สลิป: 99 บาท, ออเดอร์: 100 บาท)",
                "remark": "ยอดเงินไม่ตรง (สลิป: 99 บาท, ออเดอร์: 100 บาท)"
            }),
            ConfirmOutcome::Rejected,
            ErrorCode::AmountMismatch,
        ),
        (
            400,
            json!({
                "message": "Slip verification failed — see error_code / error_message",
                "slipUrl": "/s.jpg", "verified": false,
                "checks": { "amountMatch": true, "accountMatch": true, "notDuplicate": false },
                "error_code": "DUPLICATE_SLIP", "error_message": "ซ้ำ", "remark": "ซ้ำ",
                "duplicateOrderId": "6520zzz"
            }),
            ConfirmOutcome::Rejected,
            ErrorCode::DuplicateSlip,
        ),
        (
            400,
            json!({
                "message": "Sender account does not match the one you declared — order cancelled",
                "slipUrl": "/s", "verified": false, "cancelled": true,
                "error_code": "SENDER_ACCOUNT_MISMATCH", "error_message": "x", "remark": "x"
            }),
            ConfirmOutcome::Cancelled,
            ErrorCode::SenderAccountMismatch,
        ),
        // The docs say a banned sender cancels the order but show no body:
        // it must read as cancelled with or without the flag.
        (
            400,
            json!({
                "message": "x", "slipUrl": "/s", "verified": false, "cancelled": true,
                "error_code": "SENDER_ACCOUNT_BANNED", "error_message": "x", "remark": "x"
            }),
            ConfirmOutcome::Cancelled,
            ErrorCode::SenderAccountBanned,
        ),
        (
            400,
            json!({
                "message": "x", "slipUrl": "/s", "verified": false,
                "error_code": "SENDER_ACCOUNT_BANNED", "error_message": "x", "remark": "x"
            }),
            ConfirmOutcome::Cancelled,
            ErrorCode::SenderAccountBanned,
        ),
        (
            200,
            json!({
                "message": "Bangkok Bank slip — verifying automatically, please wait. No need to re-upload.",
                "slipUrl": "/s", "verified": false, "pendingReview": true, "verifying": true,
                "error_code": "SLIP_PENDING", "error_message": "x", "remark": "x"
            }),
            ConfirmOutcome::Verifying,
            ErrorCode::SlipPending,
        ),
        (
            200,
            json!({
                "message": "Slip received — sent for manual review. No need to re-upload.",
                "slipUrl": "/s", "verified": false, "pendingReview": true,
                "error_code": "PROVIDER_ERROR", "error_message": "x", "remark": "x"
            }),
            ConfirmOutcome::PendingReview,
            ErrorCode::ProviderError,
        ),
    ];

    for (status, body, outcome, code) in cases {
        let (server, client) = setup().await;
        Mock::given(path("/api/v2/orders/o1/confirm"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        let r = client.confirm_order("o1", vec![jpeg()]).await.unwrap();
        assert_eq!(r.outcome(), outcome);
        assert_eq!(r.error_code, Some(code.clone()));
        assert_eq!(r.http_status, status);
        assert!(r.remark.is_some());
        if code == ErrorCode::DuplicateSlip {
            assert_eq!(r.duplicate_order_id.as_deref(), Some("6520zzz"));
        }
    }
}

#[tokio::test]
async fn confirm_other_failures_are_errors() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/orders/o1/confirm"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": "Only JPG, PNG, WEBP files are supported", "code": "UNSUPPORTED_FILE_TYPE"
        })))
        .mount(&server)
        .await;
    Mock::given(path("/api/v2/orders/o2/confirm"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({
            "message": "boom", "verified": false, "error_code": "INTERNAL_ERROR"
        })))
        .mount(&server)
        .await;

    let e = client.confirm_order("o1", vec![jpeg()]).await.unwrap_err();
    assert_eq!(e.code(), Some(&ErrorCode::UnsupportedFileType));
    let e = client.confirm_order("o2", vec![jpeg()]).await.unwrap_err();
    assert_eq!(e.code(), Some(&ErrorCode::InternalError));

    assert!(matches!(
        client.confirm_order("o1", vec![]).await,
        Err(Error::InvalidRequest(_))
    ));
    assert!(matches!(
        client.confirm_order("o1", vec![jpeg(); 6]).await,
        Err(Error::InvalidRequest(_))
    ));
    assert!(matches!(
        client.confirm_order(" ", vec![jpeg()]).await,
        Err(Error::InvalidRequest(_))
    ));
}

fn order_json(id: &str) -> serde_json::Value {
    json!({
        "orderId": id,
        "type": "buy",
        "status": "completed",
        "amountThb": 100, "amountThl": 100, "receiveThl": 99, "feePercent": 1, "feeThl": 1,
        "counterparty": "staker01",
        "bank": { "name": "SCB", "accountNumber": "1", "accountName": "A", "qrUrl": null },
        "customerBank": { "accountNumber": "2", "accountName": "B" },
        "sender": { "bank": "KBANK", "accountNumber": "9876543210" },
        "paidAt": "2026-04-17T10:00:00Z",
        "completedAt": "2026-04-17T10:01:00Z",
        "createdAt": "2026-04-17T09:59:00Z",
        "slipUrl": "/api/slips/ext/x/aaa",
        "slipUrl2": "/api/slips/ext/x/bbb",
        "slipUrls": ["/api/slips/ext/x/aaa", "/api/slips/ext/x/bbb"]
    })
}

#[tokio::test]
async fn get_order() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/orders/6523abc"))
        .and(auth())
        .respond_with(ok(order_json("6523abc")))
        .mount(&server)
        .await;
    let o = client.get_order("6523abc").await.unwrap();
    assert_eq!(o.status, OrderStatus::Completed);
    assert_eq!(o.counterparty.as_deref(), Some("staker01"));
    assert_eq!(
        o.customer_bank.as_ref().unwrap().account_name.as_deref(),
        Some("B")
    );
    // The documented buy order has no refer_id; it must still decode.
    assert_eq!(o.refer_id, None);
    assert_eq!(o.all_slip_urls().len(), 2);
    assert_eq!(
        o.extra.get("slipUrl2").and_then(|v| v.as_str()),
        Some("/api/slips/ext/x/bbb")
    );
}

#[tokio::test]
async fn get_order_not_found() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/orders/nope"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({"message": "Order not found", "code": "ORDER_NOT_FOUND"})),
        )
        .mount(&server)
        .await;
    let e = client.get_order("nope").await.unwrap_err();
    assert!(e.is_not_found());
    assert_eq!(e.code(), Some(&ErrorCode::OrderNotFound));
}

#[tokio::test]
async fn list_orders_pagination_and_lookup() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/orders"))
        .and(query_param("page", "2"))
        .and(query_param("limit", "20"))
        .and(query_param_is_missing("orderId"))
        .respond_with(ok(json!({
            "page": 2, "limit": 20, "total": 21, "totalPages": 2, "orders": [order_json("last")]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/orders"))
        .and(query_param("orderId", "6523abc"))
        .respond_with(ok(json!({"page": 1, "limit": 20, "total": 1, "totalPages": 1, "orders": [order_json("6523abc")]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/orders"))
        .and(query_param("orderId", "missing"))
        .respond_with(ok(
            json!({"page": 1, "limit": 20, "total": 0, "totalPages": 0, "orders": []}),
        ))
        .mount(&server)
        .await;

    let p = client.list_orders(&ListOrders::page(2, 20)).await.unwrap();
    assert_eq!((p.page, p.total, p.total_pages), (2, 21, 2));
    assert_eq!(p.orders[0].order_id, "last");

    assert_eq!(
        client
            .find_order("6523abc")
            .await
            .unwrap()
            .unwrap()
            .order_id,
        "6523abc"
    );
    assert!(client.find_order("missing").await.unwrap().is_none());

    assert!(matches!(
        client.list_orders(&ListOrders::page(1, 101)).await,
        Err(Error::InvalidRequest(_))
    ));
    assert!(matches!(
        client.list_orders(&ListOrders::page(0, 10)).await,
        Err(Error::InvalidRequest(_))
    ));
}

#[tokio::test]
async fn list_all_orders_walks_pages() {
    let (server, client) = setup().await;
    for (page, id) in [(1, "a"), (2, "b"), (3, "c")] {
        Mock::given(path("/api/v2/orders"))
            .and(query_param("page", page.to_string()))
            .and(query_param("limit", "100"))
            .respond_with(ok(json!({
                "page": page, "limit": 100, "total": 3, "totalPages": 3, "orders": [order_json(id)]
            })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let all = client.list_all_orders().await.unwrap();
    assert_eq!(
        all.iter().map(|o| o.order_id.as_str()).collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
}

#[tokio::test]
async fn cancel_order() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/orders/6523abc/cancel"))
        .and(auth())
        .respond_with(ok(json!({ "message": "Order cancelled" })))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(
        client.cancel_order("6523abc").await.unwrap().message,
        "Order cancelled"
    );
}

// ── Step 3: sell ─────────────────────────────────────────────────────────

#[tokio::test]
async fn create_sell_and_duplicate() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/sell"))
        .and(auth())
        .and(body_json(json!({
            "amountThl": 100, "bankName": "SCB", "bankAccount": "1234567890",
            "bankAccountName": "John Doe", "refer_id": "your-ref-001"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "message": "Sell order created (THL locked in your wallet, waiting for a Staker to lock it)",
            "orderId": "6523abc", "refer_id": "your-ref-001", "price": 1, "amountThl": 100,
            "totalThb": 100, "feePercent": 1, "feeThl": 1, "lockedThl": 101,
            "nextStep": "Track status with GET /api/v2/sell/{orderId}"
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v2/sell"))
        .respond_with(ok(json!({
            "message": "Duplicate refer_id — returning the existing sell order (no new order was created)",
            "duplicate": true, "duplicateReason": "refer_id",
            "orderId": "6523abc", "refer_id": "your-ref-001", "status": "active",
            "price": 1, "amountThl": 100, "totalThb": 100, "feePercent": 1, "feeThl": 1, "lockedThl": 101,
            "nextStep": "Track status with GET /api/v2/sell/{orderId}"
        })))
        .mount(&server)
        .await;

    let req = SellRequest::new(dec!(100), "SCB", "1234567890", "John Doe").refer_id("your-ref-001");
    let first = client.create_sell(&req).await.unwrap();
    assert!(!first.duplicate);
    assert_eq!(first.locked_thl, Some(dec!(101)));

    let retry = client.create_sell(&req).await.unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.duplicate_reason.as_deref(), Some("refer_id"));
    assert_eq!(retry.status, Some(OrderStatus::Active));
    assert_eq!(retry.order_id, first.order_id);
}

#[tokio::test]
async fn create_sell_with_price_and_validation() {
    let (server, client) = setup().await;
    Mock::given(path("/api/v2/sell"))
        .and(body_json(json!({
            "amountThl": 250.5, "price": 1, "bankName": "SCB", "bankAccount": "1", "bankAccountName": "A"
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": "Insufficient THL balance", "code": "INSUFFICIENT_BALANCE"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let req = SellRequest::new(dec!(250.5), "SCB", "1", "A").price(dec!(1));
    let e = client.create_sell(&req).await.unwrap_err();
    assert_eq!(e.code(), Some(&ErrorCode::InsufficientBalance));

    for bad in [
        SellRequest::new(dec!(0), "SCB", "1", "A"),
        SellRequest::new(dec!(1), "SCB", "", "A"),
    ] {
        assert!(matches!(
            client.create_sell(&bad).await,
            Err(Error::InvalidRequest(_))
        ));
    }
}

fn sell_json() -> serde_json::Value {
    json!({
        "orderId": "6523abc", "refer_id": "your-ref-001", "status": "locked",
        "amountThl": 100, "amountThb": 100, "lockedThl": 101, "feePercent": 1, "feeThl": 1,
        "counterparty": "staker01",
        "bank": { "name": "SCB", "accountNumber": "1234567890", "accountName": "John" },
        "customerBank": { "accountNumber": "1234567890", "accountName": "John" },
        "slipUrl": "/a", "slipUrl2": "/b", "slipUrls": ["/a", "/b"],
        "note": null,
        "lockedAt": "2026-04-17T10:00:00Z", "expireAt": "2026-04-17T10:10:00Z",
        "paidAt": null, "completedAt": null, "createdAt": "2026-04-17T09:00:00Z"
    })
}

#[tokio::test]
async fn get_sell() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/sell/6523abc"))
        .and(auth())
        .respond_with(ok(sell_json()))
        .mount(&server)
        .await;
    let s = client.get_sell("6523abc").await.unwrap();
    assert_eq!(s.status, OrderStatus::Locked);
    assert_eq!(s.locked_thl, Some(dec!(101)));
    assert!(s.expire_at.is_some() && s.paid_at.is_none());
    assert_eq!(s.all_slip_urls(), ["/a", "/b"]);
}

#[tokio::test]
async fn get_sell_by_refer_encodes_and_maps_404() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/sell/by-refer"))
        .and(query_param("refer_id", "ref #1&x=y"))
        .respond_with(ok(sell_json()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/sell/by-refer"))
        .and(query_param("refer_id", "unknown"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({ "message": "Sell order not found" })),
        )
        .mount(&server)
        .await;

    let s = client
        .get_sell_by_refer("ref #1&x=y")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.order_id, "6523abc");
    assert!(client.get_sell_by_refer("unknown").await.unwrap().is_none());
}

#[tokio::test]
async fn list_sells() {
    let (server, client) = setup().await;
    let mut active = sell_json();
    active["status"] = json!("active");
    active["counterparty"] = json!(null);
    active["slipUrl"] = json!(null);
    active["slipUrls"] = json!([]);
    Mock::given(method("GET"))
        .and(path("/api/v2/sell"))
        .and(auth())
        .respond_with(ok(json!({ "orders": [active] })))
        .mount(&server)
        .await;
    let list = client.list_sells().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].status, OrderStatus::Active);
    assert!(list[0].counterparty.is_none());
    assert!(list[0].all_slip_urls().is_empty());
}

#[tokio::test]
async fn cancel_sell() {
    let (server, client) = setup().await;
    Mock::given(method("DELETE"))
        .and(path("/api/v2/sell/6523abc"))
        .and(auth())
        .respond_with(ok(
            json!({ "message": "Sell order cancelled (THL refunded)" }),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/v2/sell/locked1"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": "Order cannot be cancelled in its current status", "code": "ORDER_NOT_CANCELABLE"
        })))
        .mount(&server)
        .await;
    assert_eq!(
        client.cancel_sell("6523abc").await.unwrap().message,
        "Sell order cancelled (THL refunded)"
    );
    assert_eq!(
        client.cancel_sell("locked1").await.unwrap_err().code(),
        Some(&ErrorCode::OrderNotCancelable)
    );
}
