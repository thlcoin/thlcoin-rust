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

Using an AI coding agent? Point it at [AGENTS.md](AGENTS.md): the same rules in a compact form.

## Contents

- [Coverage](#coverage)
- [Install](#install)
- [Getting started](#getting-started)
- [Buy (deposit)](#buy-deposit)
- [Sell (withdraw)](#sell-withdraw)
- [Webhooks](#webhooks)
- [Errors](#errors)
- [Retrying safely](#retrying-safely)
- [Order statuses](#order-statuses)
- [Notes from the API docs](#notes-from-the-api-docs)
- [Testing your integration](#testing-your-integration)
- [Production checklist](#production-checklist)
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

Requires Rust 1.85+ (edition 2024) and a Tokio runtime. `Decimal` is re-exported as `thlcoin::Decimal`. Add these only if you need them:

| Crate | When |
| --- | --- |
| `rust_decimal = { version = "1", features = ["macros"] }` | You want `dec!(100.25)` literals |
| `chrono = "0.4"` | You name `DateTime<Utc>` yourself (order timestamps use it) |
| `reqwest = "0.13"` | You pass your own HTTP client. It must be 0.13, the version this crate uses |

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

Create one `Client` at startup and clone it into your handlers: clones share one connection pool. Its `Debug` output hides the API key.

The default timeout is 30 seconds. For another timeout or a proxy, bring your own `reqwest::Client`:

```rust
use std::time::Duration;
use thlcoin::Client;

fn build(key: &str) -> Result<Client, Box<dyn std::error::Error>> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    Ok(Client::with_http_client("https://thlcoin.com", key, http)?)
}
```

Read-only setup calls:

```rust
use thlcoin::Client;

async fn setup_info(client: &Client) -> thlcoin::Result<()> {
    let fees = client.fees().await?; // percentages of the order amount
    println!("buy {:?}% / sell {:?}%", fees.buy_fee_percent, fees.sell_fee_percent);

    for bank in client.banks().await? {
        // `code` is what BuyRequest::sender and SellRequest::new expect
        println!("{} {:?}", bank.code, bank.name_th);
    }
    Ok(())
}
```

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
        ConfirmOutcome::Cancelled => println!("sender mismatch or banned, order cancelled"),
    }
    Ok(())
}
```

Limits and required fields (enforced by the server):

- Minimum 100 THB (`BUY_AMOUNT_BELOW_MIN`), maximum 100,000 THB (`AMOUNT_ABOVE_MAX`) per order.
- Some accounts must send `.sender(bank, account)` with every buy; leaving it out fails with `SENDER_REQUIRED`.

About `confirm_order`:

- When a slip fails, the server answers HTTP 400, but the client returns **`Ok(ConfirmResponse)`**. Decide with `outcome()` and `error_code` (e.g. `AMOUNT_MISMATCH`, `DUPLICATE_SLIP`). `remark` is a Thai message you can show the customer as is.
- Other failures (wrong file type, unknown order, 500) are `Err(Error::Api)`.
- `Slip::from_bytes(bytes, "name.jpg")` works with files from an upload form. The type is detected from magic bytes (JPG/PNG/WEBP) and the 5MB limit is checked before sending.
- On `DUPLICATE_SLIP`, `duplicate_order_id` is the order that already used the slip.

What to do for each `outcome()`:

| `ConfirmOutcome` | Order status | Your next step |
| --- | --- | --- |
| `Verified` | `Completed` | Credit the customer, once per `order_id` |
| `Verifying` | `Verifying` | Wait for the webhook or poll. Do not re-upload |
| `PendingReview` | `Review` | Staff will decide. Do not re-upload |
| `Rejected` | `Rejected` | Show `remark`, let the customer upload another slip |
| `Cancelled` | `Cancelled` | Stop. The payer did not match or is banned; open a new order if needed |

To let the customer pay on a hosted page instead, send them `order.embed_url` (or put it in an `<iframe>` after allowing your domain on the API Keys page). They upload the slip there, and you get the result by webhook. `embed_url` is only in the `create_buy` response, so store it.

Slip URLs can be relative (`/api/slips/...`). Resolve them with `client.base_url().join(url)`.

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

Poll when you cannot receive webhooks. Every 5–10 seconds is enough:

```rust
use std::time::Duration;
use thlcoin::{Client, OrderStatus};

/// Returns once the order is completed, cancelled, or needs a new slip (rejected).
async fn wait_for_buy(client: &Client, order_id: &str) -> thlcoin::Result<OrderStatus> {
    loop {
        let status = client.get_order(order_id).await?.status;
        match status {
            OrderStatus::WaitingPayment | OrderStatus::Verifying | OrderStatus::Review => {
                tokio::time::sleep(Duration::from_secs(5)).await; // tokio feature "time"
            }
            other => return Ok(other),
        }
    }
}
```

Put a limit around it (`tokio::time::timeout`): `Review` waits for a person and can take a while.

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
- `locked_thl` is the amount plus the fee, so the wallet needs more than `amount_thl`.
- `Rejected` on a sell means the staker's slip failed. The THL stays locked and the staker retries, so do not refund your customer yet. `Cancelled` is the one that returns the THL.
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
        // Deposit done: credit the latest amount_thl, once per order_id.
        // event.order.reopened == true: previously reported cancelled/rejected,
        // but it really completed. Your state machine must accept this.
        _ if event.is_credit() => {}
        // Withdrawal paid out: mark it done. Do NOT credit the customer.
        WebhookEventType::OrderCompleted if event.order.order_type.as_deref() == Some("sell") => {}
        // Completed, but no order type: look it up (find_order / get_sell) before acting
        WebhookEventType::OrderCompleted => {}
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

4. **Credit only when `is_credit()` is `true`.** Buys and sells share the same events; `is_credit()` is `true` only for a completed *buy*. A completed sell is a withdrawal paid out. If `order_type` is missing it is `false`, so look the order up instead of ignoring it.
5. **Store first, then answer 2xx.** After a 2xx the server does not send that delivery again.

| Event | Buy | Sell |
| --- | --- | --- |
| `OrderVerifying` | Wait, not final | – |
| `OrderCompleted` | Credit the customer | Mark the withdrawal as paid |
| `OrderRejected` | Ask for a new slip | Keep waiting, the staker retries |
| `OrderCancelled` | Close it, but accept a later `reopened` | THL is back in your wallet; release the customer's funds |
| `OrderAdjusted` | Update the amount, no credit | – |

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
            Some(ErrorCode::SenderRequired) => { /* add .sender(bank, account) and resend */ }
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

Branch on `code()` / `status()`, never on `message`: it is for humans and sometimes in Thai. Both `Error` and new server codes can grow, so always keep a `_` arm; an unknown code arrives as `ErrorCode::Other(String)`.

Codes worth handling:

| `ErrorCode` | Meaning | What to do |
| --- | --- | --- |
| `BuyAmountBelowMin`, `AmountBelowMin`, `AmountAboveMax` | Outside 100–100,000 (buy) or 200–100,000 (sell) THB | Ask for another amount, or split it |
| `VolumeCapExceeded` | Daily volume cap reached | Smaller amount, or wait for midnight Thai time |
| `NoLiquidity` | No staker can take it now | Try again later |
| `BankNotAccepted` | That bank is paused | Another bank, or later |
| `SenderRequired` | Your account must declare the payer | Add `.sender(bank, account)` |
| `SenderAccountBanned`, `BankAccountBanned` | Banned bank account | Use another account; retrying will not help |
| `InsufficientBalance` | Not enough THL for amount + fee | Top up, or sell less |
| `BankInfoRequired` | Sell without full bank details | Send bank, account number and name |
| `PriceNotAllowed` | Sell price other than 1 | Leave `price` out |
| `OrderNotCancelable` | Too late to cancel | Re-read the order and follow its status |
| `UnsupportedFileType`, `FileTooLarge`, `SlipInvalidImage` | Bad slip image | Ask for a clear JPG/PNG/WEBP up to 5MB |
| `AccountNotLinked`, `FeeExceedsAmount` | Account setup problem | Contact the THL Coin admin |

Slip codes (`AmountMismatch`, `AccountMismatch`, `DuplicateSlip`, `SlipUnreadable`, ...) arrive in `ConfirmResponse::error_code`, not as an `Err`.

## Retrying safely

A timeout (`Error::Http`) on a call that changes something does not tell you whether the server acted.

| Call | After a timeout |
| --- | --- |
| Any `GET` method | Just retry |
| `create_sell` with a `refer_id` | Resend with the **same** `refer_id`; you get the existing order back |
| `create_sell` without one | Check `list_sells` first. Better: always set `refer_id` |
| `create_buy` | Look for the order first (below), then retry only if it is not there |
| `confirm_order` | `get_order` first; upload again only if it is still `WaitingPayment` or `Rejected` |
| `cancel_order`, `cancel_sell` | Read the order; cancel again only if it is not `Cancelled` |

Finding a buy order you lost the response for:

```rust
use chrono::{DateTime, Utc};
use thlcoin::{Client, Decimal, ListOrders, Order};

/// `started` is the time just before create_buy; go back a little for clock drift.
/// `sender_account` is the number you declared with BuyRequest::sender.
async fn find_lost_buy(
    client: &Client,
    amount: Decimal,
    sender_account: &str,
    started: DateTime<Utc>,
) -> thlcoin::Result<Option<Order>> {
    let page = client.list_orders(&ListOrders::page(1, 100)).await?; // newest first
    Ok(page.orders.into_iter().find(|o| {
        o.amount_thl == amount
            && o.created_at.is_some_and(|t| t >= started)
            && o.sender.as_ref().and_then(|s| s.account_number.as_deref()) == Some(sender_account)
    }))
}
```

Without a declared sender, two customers buying the same amount at the same moment look alike. Declaring the sender on every buy avoids that.

## Order statuses

`OrderStatus` is shared by buy orders, sell orders and webhooks.

| Status | Buy | Sell |
| --- | --- | --- |
| `WaitingPayment` | Waiting for transfer + slip | – |
| `Verifying` | Bangkok Bank slip, auto re-check in ~1 min | – |
| `Review` | Sent to staff | – |
| `Active` | – | Waiting for a staker |
| `Locked` | – | Staker locked it, paying (10 min timeout) |
| `Rejected` | Slip failed, re-upload allowed | Staker's slip failed (lock kept, staker retries) |
| `Completed` | THL credited | Money sent to your account |
| `Cancelled` | Cancelled | Cancelled (THL refunded) |
| `Other(String)` | A status this version does not know: treat as "not final" and log it | same |

`OrderStatus::is_final()` is `true` for `Completed` and `Cancelled`. A cancelled buy can still complete later (`reopened`), so never delete it.

## Notes from the API docs

- **There is no sandbox.** Test with small amounts.
- **`/buy` has no idempotency key.** After a timeout, check `list_orders` (newest first) before trying again, matching on amount, `created_at` and `sender`. Do not rely on `refer_id` there: the docs do not list it among the fields of a buy order. `/sell` deduplicates by `refer_id`.
- Unpaid buy orders auto-cancel after 10 minutes.
- No rate limit yet, but poll every 5–10 seconds at most, or use webhooks.
- API keys never expire. If one leaks, revoke it on the API Keys page and create a new one.
- Times are ISO 8601 UTC (decoded as `chrono::DateTime<Utc>`).

## Testing your integration

There is no sandbox, so point the client at a mock server. With [wiremock](https://docs.rs/wiremock):

```rust
use serde_json::json;
use thlcoin::{Client, webhook};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

#[tokio::test]
async fn reads_wallet() {
    let server = MockServer::start().await;
    Mock::given(path("/api/v2/wallet"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "user01", "balanceThl": 1500.50
        })))
        .mount(&server)
        .await;

    let client = Client::new(&server.uri(), "sk_web_test").unwrap();
    assert_eq!(client.wallet().await.unwrap().username, "user01");
}

#[test]
fn accepts_signed_webhook() {
    let body = br#"{"event":"order.completed","order":{"orderId":"1","type":"buy","status":"completed"}}"#;
    let header = webhook::sign(b"test-secret", body);
    assert!(webhook::parse(b"test-secret", body, Some(&header)).is_ok());
}
```

More sample payloads are in [tests/api.rs](tests/api.rs) and [tests/webhook.rs](tests/webhook.rs).

## Production checklist

- [ ] API key and webhook secret live on the server only, outside the repository.
- [ ] Every `order_id` is stored as soon as `create_buy` / `create_sell` returns.
- [ ] Credits are unique per `order_id`, even if `/confirm` and the webhook arrive together.
- [ ] Every sell has its own `refer_id`, saved **before** the request is sent.
- [ ] `create_buy` is never retried without checking for an existing order.
- [ ] Webhooks are verified on the raw body, and buys and sells are handled separately.
- [ ] `reopened: true` can move a cancelled order to completed.
- [ ] Unknown statuses and codes (`Other`) are logged, not treated as success or failure.
- [ ] Amounts stay `Decimal` all the way to your database.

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
