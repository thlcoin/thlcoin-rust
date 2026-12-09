# thlcoin-rust

[![crates.io](https://img.shields.io/crates/v/thlcoin.svg)](https://crates.io/crates/thlcoin)
[![docs.rs](https://img.shields.io/docsrs/thlcoin)](https://docs.rs/thlcoin)
[![MSRV](https://img.shields.io/crates/msrv/thlcoin)](https://crates.io/crates/thlcoin)
[![license](https://img.shields.io/crates/l/thlcoin.svg)](LICENSE)

Unofficial async Rust client for the **THL Coin API v2** (`web` role): open buy orders (deposits), upload transfer slips for automatic verification, open sell orders (withdrawals to a bank account), and verify webhook signatures.

- Every amount is a [`Decimal`](https://docs.rs/rust_decimal), never `f64`.
- Statuses, error codes and event names are typed enums with an `Other(String)` fallback, so new server values never break parsing.
- The client never retries on its own: `POST /buy` has no idempotency key, so a blind retry could open a second order.

> Money model: **THB ⇄ THL ⇄ USDT**. Buy/sell move THB↔THL (1 THL ≈ 1 THB); swap moves THL↔USDT (BEP20 on BSC).

## Contents

- [Coverage](#coverage)
- [Install](#install)
- [Getting started](#getting-started)
- [Buy (deposit)](#buy-deposit)
- [Sell (withdraw)](#sell-withdraw)
- [Webhooks](#webhooks)
- [Errors](#errors)
- [Order statuses](#order-statuses)
- [Notes from the API docs](#notes-from-the-api-docs)
- [Development](#development)

## Coverage

Every endpoint in the web-role API docs (`/api/v2`):

| Endpoint | `Client` method | Purpose |
| --- | --- | --- |
| `GET /wallet` | `wallet()` | THL balance + USDT wallet balance/address |
| `GET /fees` | `fees()` | Buy/sell fees and the swap rate |
| `GET /banks` | `banks()` | Supported banks, sorted by `sortOrder` |
| `POST /buy` | `create_buy()` | Open a buy order; returns the account to pay |
| `POST /orders/{id}/confirm` | `confirm_order()` | Upload 1–5 slips (multipart) |
| `GET /orders/{id}` | `get_order()` | One buy order |
| `GET /orders?page=&limit=` | `list_orders()`, `list_all_orders()` | Paged buy orders / walk every page |
| `GET /orders?orderId=` | `find_order()` | Look up by order id (`None` if missing) |
| `POST /orders/{id}/cancel` | `cancel_order()` | Cancel an unfinished buy order |
| `POST /sell` | `create_sell()` | Open a sell order (locks THL) |
| `GET /sell/{id}` | `get_sell()` | Sell order status |
| `GET /sell/by-refer?refer_id=` | `get_sell_by_refer()` | Status by your `refer_id` (`None` if missing) |
| `GET /sell` | `list_sells()` | All sell orders |
| `DELETE /sell/{id}` | `cancel_sell()` | Cancel a sell order (only while `active`) |
| Webhook | `webhook::parse()`, `webhook::verify_signature()` | Check `X-Webhook-Signature` and decode the payload |

> `/swap` is mentioned in the docs but its request/response format is not documented, so it is not wrapped yet.

## Install

```toml
[dependencies]
thlcoin = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Requires Rust 1.85+ (edition 2024).

## Getting started

1. Create an API key on the **API Keys** page (format `sk_web_xxxx_yyyy`). It is shown once, so copy it right away.
2. Keep the key on your server. Never ship it in client-side code.

```rust
use thlcoin::Client;

#[tokio::main]
async fn main() -> thlcoin::Result<()> {
    let key = std::env::var("THLCOIN_API_KEY").expect("set THLCOIN_API_KEY");
    let client = Client::new("https://thlcoin.com", key)?;

    let wallet = client.wallet().await?;
    println!("{}: {} THL", wallet.username, wallet.balance_thl);
    Ok(())
}
```

`Client` is cheap to clone (clones share one connection pool) and defaults to a 30 second timeout. For your own proxy or timeouts, use `Client::with_http_client(base_url, key, reqwest_client)`.

## Buy (deposit)

Flow: open an order → the customer transfers to the returned account → upload the slip → automatic verification → THL credited.

```rust
use thlcoin::{BuyRequest, Client, ConfirmOutcome, Decimal, Slip};

async fn deposit(client: &Client) -> thlcoin::Result<()> {
    // 1) Open the order. Using the customer's account as refer_id makes it
    //    easy to find their pending order when a slip arrives later.
    let req = BuyRequest::new(Decimal::from(100))
        .refer_id("cust-42")
        .sender("KBANK", "9876543210"); // optional: a mismatching slip cancels the order
    let order = client.create_buy(&req).await?;

    // 2) Ask the customer to transfer order.amount_thb to order.bank
    //    (order.bank.qr_url = QR image if any, order.embed_url = hosted payment page)
    println!(
        "transfer {} THB to {:?} {:?}",
        order.amount_thb, order.bank.name, order.bank.account_number
    );

    // 3) Upload the slip (1–5 slips; their total must match the order)
    let slip = Slip::from_path("slip.jpg").await?;
    let res = client.confirm_order(&order.order_id, vec![slip]).await?;

    match res.outcome() {
        ConfirmOutcome::Verified => println!("credited {:?} THL", res.receive_thl),
        ConfirmOutcome::Verifying => println!("Bangkok Bank slip: auto re-check in ~1 min, do not re-upload"),
        ConfirmOutcome::PendingReview => println!("sent to staff, do not re-upload"),
        ConfirmOutcome::Rejected => println!("slip rejected: {:?} (upload another)", res.remark),
        ConfirmOutcome::Cancelled => println!("sender mismatch, order cancelled"),
    }
    Ok(())
}
```

About `confirm_order`:

- When a slip fails, the server answers HTTP 400, but the client returns **`Ok(ConfirmResponse)`**. Decide with `outcome()` and `error_code` (e.g. `AMOUNT_MISMATCH`, `DUPLICATE_SLIP`). `remark` is a Thai message you can show the customer as is.
- Other failures (wrong file type, unknown order, 500) are `Err(Error::Api)`.
- `Slip::from_bytes(bytes, "name.jpg")` works with files from an upload form. The type is detected from magic bytes (JPG/PNG/WEBP) and the 5MB limit is checked before sending.
- On `DUPLICATE_SLIP`, `duplicate_order_id` is the order that already used the slip.

Status, lookup and cancel:

```rust
use thlcoin::{Client, ListOrders, OrderStatus};

async fn manage(client: &Client, order_id: &str) -> thlcoin::Result<()> {
    let order = client.get_order(order_id).await?;
    if order.status == OrderStatus::WaitingPayment {
        client.cancel_order(order_id).await?;
    }

    let page = client.list_orders(&ListOrders::page(1, 20)).await?; // limit max 100
    println!("{} orders over {} pages", page.total, page.total_pages);

    let all = client.list_all_orders().await?; // every page, 100 per request
    let found = client.find_order(order_id).await?; // Option<Order>
    println!("{} {}", all.len(), found.is_some());
    Ok(())
}
```

## Sell (withdraw)

Flow: open a sell order (THL locked) → `active`, waiting for a staker → `locked`, staker pays → slip verified → `completed`.

```rust
use thlcoin::{Client, Decimal, OrderStatus, SellRequest};

async fn withdraw(client: &Client) -> thlcoin::Result<()> {
    // refer_id is the idempotency key: one new value per withdrawal
    let req = SellRequest::new(Decimal::from(500), "SCB", "1234567890", "John Doe")
        .refer_id("wd-0001");

    let sell = client.create_sell(&req).await?;
    if sell.duplicate {
        // resent with the same refer_id: the existing order, no extra THL locked
        println!("existing order: {}", sell.order_id);
    }
    println!("locked {:?} THL", sell.locked_thl);

    let status = client.get_sell(&sell.order_id).await?.status;
    if status == OrderStatus::Active {
        client.cancel_sell(&sell.order_id).await?; // only while active
    }

    // timed out while opening and never got the orderId? look it up by refer_id
    if let Some(o) = client.get_sell_by_refer("wd-0001").await? {
        println!("{} {}", o.order_id, o.status);
    }

    for o in client.list_sells().await? {
        println!("{} {} {:?}", o.order_id, o.status, o.all_slip_urls());
    }
    Ok(())
}
```

- `price` is currently fixed at 1 THB/THL. Leave it out; any other value is rejected with `PRICE_NOT_ALLOWED`.
- Minimum 200 THB, maximum 100,000 THB per order (enforced by the server).
- The same destination account and amount within 10 seconds is treated as a retry (`duplicate_reason = "recent_identical"`).

## Webhooks

Set a callback URL on the API Keys page. The server POSTs JSON with `X-Webhook-Signature: sha256=<hex>` on every order status change. Answer 2xx; otherwise it retries 3 times.

Example with [axum](https://docs.rs/axum). **Verify against the raw body**; never re-serialize parsed JSON first.

```rust
use axum::{body::Bytes, http::{HeaderMap, StatusCode}};
use thlcoin::{WebhookEventType, webhook};

async fn thlcoin_webhook(headers: HeaderMap, body: Bytes) -> StatusCode {
    let secret = std::env::var("THLCOIN_WEBHOOK_SECRET").unwrap_or_default();
    let sig = headers
        .get(webhook::SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok());

    let event = match webhook::parse(secret.as_bytes(), &body, sig) {
        Ok(e) => e,
        Err(_) => return StatusCode::UNAUTHORIZED,
    };

    match event.event {
        // The only event that moves money: use the latest amount_thl, once per order_id
        WebhookEventType::OrderCompleted => {
            // event.order.reopened == true: previously reported cancelled/rejected,
            // but it really completed. Your state machine must accept this.
        }
        WebhookEventType::OrderAdjusted => { /* informational: amount changed, no credit yet */ }
        WebhookEventType::OrderCancelled => { /* event.order.reason / reason_code */ }
        _ => {}
    }
    StatusCode::OK
}
```

Rules from the docs:

1. **Be idempotent on `order_id`.** You can get both the `/confirm` response and a webhook for the same result.
2. **`order.adjusted` is not a credit.** The credit is the `order.completed` that follows, with the new `amount_thl`.
3. **Accept `reopened: true`.** An order reported as `cancelled` can later arrive as `completed` (most within an hour, some up to 24 hours). Rejecting it leaves your books out of sync with the wallet.

Not using axum? `webhook::verify_signature(secret, raw_body, header_value) -> bool` works with any framework.

## Errors

```rust
use thlcoin::{BuyRequest, Client, Decimal, Error, ErrorCode};

async fn open_buy(client: &Client) {
    match client.create_buy(&BuyRequest::new(Decimal::from(100))).await {
        Ok(order) => println!("{}", order.order_id),
        Err(e) => match e.code() {
            Some(ErrorCode::NoLiquidity) => { /* no staker available, retry later */ }
            Some(ErrorCode::VolumeCapExceeded) => { /* daily cap; resets at midnight Thai time */ }
            Some(ErrorCode::BankNotAccepted) => { /* bank closed for now, use another */ }
            _ if e.is_unauthorized() => { /* bad key or suspended account */ }
            _ => match e {
                // may or may not have reached the server: look the order up before retrying
                Error::Http(_) => {}
                // failed a local check (amount <= 0, refer_id too long, ...); nothing was sent
                Error::InvalidRequest(msg) => eprintln!("{msg}"),
                other => eprintln!("{other}"),
            },
        },
    }
}
```

| Variant | When |
| --- | --- |
| `Error::Api(ApiError)` | Non-success status; has `status`, `message`, `code: Option<ErrorCode>`, `body` |
| `Error::Http` | Network failure / timeout |
| `Error::Decode` | 2xx with an unexpected JSON shape (raw `body` kept for logging) |
| `Error::InvalidRequest` | Failed a local check; no request was sent |
| `Error::Io` | Could not read a slip file |

Branch on `code()` / `status()`, never on `message`: it is for humans and sometimes in Thai.

## Order statuses

`OrderStatus` is shared by buy orders, sell orders and webhooks.

| Status | Buy | Sell |
| --- | --- | --- |
| `WaitingPayment` | Waiting for transfer + slip | – |
| `Verifying` | Bangkok Bank slip, auto re-check in ~1 min | – |
| `Review` | Sent to staff | – |
| `Active` | – | Waiting for a staker |
| `Locked` | – | Staker locked it, paying (10 min timeout) |
| `Rejected` | Slip failed, re-upload allowed | Staker's slip failed (lock kept) |
| `Completed` | THL credited | Money sent to your account |
| `Cancelled` | Cancelled | Cancelled (THL refunded) |

## Notes from the API docs

- **There is no sandbox.** Test with small amounts.
- **`/buy` has no idempotency key.** After a timeout, check with `find_order` / `list_orders` before trying again. `/sell` deduplicates by `refer_id`.
- Unpaid buy orders auto-cancel after 10 minutes.
- No rate limit yet, but poll every 5–10 seconds at most, or use webhooks.
- API keys never expire. If one leaks, revoke it on the API Keys page and create a new one.
- Times are ISO 8601 UTC (decoded as `chrono::DateTime<Utc>`).

## Development

```bash
cargo test
```

All tests run against a mock server ([wiremock](https://docs.rs/wiremock)) using the example payloads from the docs; they never call the real API.

Try the real API read-only (opens no orders, moves no money):

```bash
THLCOIN_API_KEY=sk_web_... cargo run --example quickstart
```

## License

MIT, see [LICENSE](LICENSE).

This project is not affiliated with or endorsed by THL Coin.
