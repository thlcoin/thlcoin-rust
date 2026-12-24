# AGENTS.md

Guide for AI coding agents (and people in a hurry) working with `thlcoin`, an unofficial async Rust client for the THL Coin web API v2 (`/api/v2`).

- **Using the crate in another project:** read [Part 1](#part-1-using-the-crate).
- **Changing this repository:** read [Part 2](#part-2-changing-this-repository) too.

Longer explanations and full examples are in [README.md](README.md).

---

# Part 1: Using the crate

## Rules that protect money

This API moves real money and has no sandbox. Follow these even if the task does not mention them.

1. **Never retry `create_buy` blindly.** It has no idempotency key. After `Error::Http`, look in `list_orders` first.
2. **Always set `refer_id` on `create_sell`**, new for each withdrawal and saved before sending. After a timeout, resend the same one: you get the existing order with `duplicate: true`.
3. **Credit once per `order_id`.** The `/confirm` response and a webhook can both report the same result.
4. **Credit only when `WebhookEvent::is_credit()` is `true`.** It means a completed *buy*. A completed *sell* has the same event name but is a withdrawal paid out. Without an `order_type` it is `false`: look the order up, do not ignore it. (Before 0.1.2 it was also `true` for sells.)
5. **`order.adjusted` is not a credit.** Wait for the `order.completed` that follows and use its `amount_thl`.
6. **Accept `reopened: true`.** An order reported as cancelled or rejected can still complete, up to about 24 hours later.
7. **Verify webhooks on the raw body bytes**, before any JSON parsing.
8. **Use `Decimal`, never `f64`**, for amounts, including in your database.
9. **Do not call money-moving methods against the real API** to test (`create_buy`, `create_sell`, `confirm_order`, cancels) unless the user asks for it. Use a mock server.
10. **Keep the API key and webhook secret server-side**, read from the environment, never in code or logs.

## Setup

```toml
[dependencies]
thlcoin = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Rust 1.85+. `Decimal` is re-exported as `thlcoin::Decimal`. Create one `Client` and clone it; clones share the connection pool.

```rust
use thlcoin::Client;

fn client() -> thlcoin::Result<Client> {
    let key = std::env::var("THLCOIN_API_KEY").expect("set THLCOIN_API_KEY");
    Client::new("https://thlcoin.com", key) // no /api/v2 here, the crate adds it
}
```

## Method map

All methods are `async` on `Client` and return `thlcoin::Result<T>`.

| Task | Method | Returns | Moves money or changes an order |
| --- | --- | --- | --- |
| Balance | `wallet()` | `Wallet` | no |
| Fee percentages | `fees()` | `Fees` | no |
| Bank codes | `banks()` | `Vec<Bank>` | no |
| Open a deposit | `create_buy(&BuyRequest)` | `BuyOrderCreated` | **yes** |
| Upload 1–5 slips | `confirm_order(&str, Vec<Slip>)` | `ConfirmResponse` | **yes** |
| One buy order | `get_order(&str)` | `Order` | no |
| Page of buy orders | `list_orders(&ListOrders)` | `OrderPage` | no |
| Every buy order | `list_all_orders()` | `Vec<Order>` | no (one request per 100 orders) |
| Buy order that may not exist | `find_order(&str)` | `Option<Order>` | no |
| Cancel a deposit | `cancel_order(&str)` | `MessageResponse` | **yes** |
| Open a withdrawal | `create_sell(&SellRequest)` | `SellOrderCreated` | **yes** |
| One sell order | `get_sell(&str)` | `SellOrder` | no |
| Sell order by your reference | `get_sell_by_refer(&str)` | `Option<SellOrder>` | no |
| All sell orders | `list_sells()` | `Vec<SellOrder>` | no |
| Cancel a withdrawal | `cancel_sell(&str)` | `MessageResponse` | **yes** |

Not async, in `thlcoin::webhook`: `parse(secret, raw_body, Some(header))`, `verify_signature(secret, raw_body, header)`, `sign(secret, body)` (for tests), `SIGNATURE_HEADER`.

`/swap` is not wrapped: its request and response are not documented. Do not guess them.

## Buy: customer deposits THB

```rust
use thlcoin::{BuyRequest, Client, ConfirmOutcome, Decimal, Slip};

async fn deposit(client: &Client, image: Vec<u8>) -> thlcoin::Result<()> {
    let req = BuyRequest::new(Decimal::from(100)) // 100 to 100,000 THB
        .refer_id("cust-42") // yours, max 128 chars, echoed in webhooks
        .sender("KBANK", "9876543210"); // recommended; some accounts require it
    let order = client.create_buy(&req).await?;
    // Save order.order_id now. Show order.bank and order.amount_thb to the customer.

    let slip = Slip::from_bytes(image, "slip.jpg")?; // JPG/PNG/WEBP, max 5MB
    let res = client.confirm_order(&order.order_id, vec![slip]).await?;
    match res.outcome() {
        ConfirmOutcome::Verified => {} // credit once per order_id
        ConfirmOutcome::Verifying | ConfirmOutcome::PendingReview => {} // wait, no re-upload
        ConfirmOutcome::Rejected => {} // show res.remark, ask for another slip
        ConfirmOutcome::Cancelled => {} // over; open a new order if needed
    }
    Ok(())
}
```

A slip that fails is **`Ok`**, not `Err`, although the server answers HTTP 400. Always check `outcome()`. The reason is in `res.error_code`.

## Sell: customer withdraws to a bank

```rust
use thlcoin::{Client, Decimal, SellRequest};

async fn withdraw(client: &Client, withdrawal_id: &str) -> thlcoin::Result<String> {
    let req = SellRequest::new(Decimal::from(500), "SCB", "1234567890", "John Doe") // 200 to 100,000 THB
        .refer_id(withdrawal_id); // idempotency key
    let sell = client.create_sell(&req).await?; // locks amount + fee
    Ok(sell.order_id) // completes later: webhook or get_sell
}
```

- Do not set `price`; anything but 1 is refused.
- `Rejected` on a sell is not final: the staker retries and the THL stays locked. Only `Cancelled` returns it.
- `cancel_sell` works only while the order is `Active`.
- The same account and amount within 10 seconds returns the earlier order (`duplicate_reason = "recent_identical"`), even with a new `refer_id`.

## Webhooks

```rust
use thlcoin::{WebhookEventType, webhook};

/// Returns the HTTP status to answer with.
fn handle(secret: &[u8], raw_body: &[u8], signature: Option<&str>) -> u16 {
    let Ok(event) = webhook::parse(secret, raw_body, signature) else {
        return 401;
    };
    match event.event {
        _ if event.is_credit() => {} // completed buy: credit amount_thl, once per order_id
        WebhookEventType::OrderCompleted if event.order.order_type.as_deref() == Some("sell") => {} // withdrawal paid
        WebhookEventType::OrderCompleted => {} // no type: look it up (find_order / get_sell) before acting
        WebhookEventType::OrderCancelled => {} // reason / reason_code; may be reopened later
        _ => {} // verifying, rejected, adjusted, unknown: no money moves
    }
    200 // only after your changes are saved; otherwise the server retries up to 3 times
}
```

## Errors

```rust
use thlcoin::{Error, ErrorCode};

fn describe(e: &Error) -> &'static str {
    match e.code() {
        Some(ErrorCode::SenderRequired) => "send .sender(bank, account)",
        Some(ErrorCode::NoLiquidity | ErrorCode::BankNotAccepted) => "try later or use another bank",
        Some(ErrorCode::VolumeCapExceeded) => "daily cap reached, resets at midnight Thai time",
        _ => match e {
            Error::Http(_) => "unknown result: look the order up before retrying",
            Error::InvalidRequest(_) => "failed a local check, nothing was sent",
            _ if e.is_unauthorized() => "bad API key or suspended account",
            _ => "log it",
        },
    }
}
```

- Branch on `code()` and `status()`, never on `message`.
- `Error` is `#[non_exhaustive]`, and `ErrorCode`, `OrderStatus` and `WebhookEventType` have `Other(String)`. Keep a `_` arm.
- `get_order` returns `Err` for an unknown id (`is_not_found()`); `find_order` and `get_sell_by_refer` return `Ok(None)`.

## Common mistakes

| Mistake | Instead |
| --- | --- |
| Base URL with `/api/v2` | `https://thlcoin.com` |
| Treating `Ok(ConfirmResponse)` as paid | Check `outcome() == ConfirmOutcome::Verified` |
| Crediting on `event == OrderCompleted` | Use `is_credit()`; sells complete with the same event |
| Finding a lost buy by `refer_id` | Match amount, `created_at` and `sender`; `Order::refer_id` may be `None` |
| Expecting `embed_url` on `Order` | It is only in `BuyOrderCreated`; store it |
| Using `slip_url` as a full URL | It can be relative: `client.base_url().join(url)` |
| Reading only `slip_url` | `all_slip_urls()` covers one or many |
| Polling every second | Every 5–10 seconds, or use webhooks |
| Passing a `reqwest` 0.12 client | `with_http_client` needs `reqwest` 0.13 |

## Testing code that uses the crate

Start a [wiremock](https://docs.rs/wiremock) server and pass its address as the base URL: `Client::new(&server.uri(), "sk_web_test")`. Use `webhook::sign` to build valid signature headers. Sample payloads are in [tests/api.rs](tests/api.rs) and [tests/webhook.rs](tests/webhook.rs).

---

# Part 2: Changing this repository

## Layout

| Path | Contents |
| --- | --- |
| [src/client.rs](src/client.rs) | `Client`, URL building, sending, decoding |
| [src/account.rs](src/account.rs) | `wallet`, `fees`, `banks` |
| [src/buy.rs](src/buy.rs) | Buy orders and slip confirmation |
| [src/sell.rs](src/sell.rs) | Sell orders |
| [src/slip.rs](src/slip.rs) | Slip image checks |
| [src/webhook.rs](src/webhook.rs) | Signature check and payloads |
| [src/codes.rs](src/codes.rs) | `OrderStatus`, `ErrorCode`, `WebhookEventType` |
| [src/error.rs](src/error.rs) | `Error`, `ApiError` |
| [src/model.rs](src/model.rs) | Shared shapes and local checks |
| [tests/](tests/) | Tests against a mock server |

## Commands

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

Tests never touch the real API. `cargo run --example quickstart` does (read-only) and needs `THLCOIN_API_KEY`.

## Conventions

- **Source of truth:** the API docs at `https://thlcoin.com/dashboard/web/api-docs` (login required). Do not invent endpoints, fields or codes. Where the docs are silent or contradict themselves, say so in a doc comment.
- **Tolerant decoding:** only fields the crate cannot work without are required. Others are `Option` or `#[serde(default)]`. Order and confirm types keep unknown fields in `extra`.
- **New enum values** go in `src/codes.rs` through `string_enum!`, which keeps `Other(String)`.
- **Amounts** are `Decimal`, sent as JSON numbers through `model::num`.
- **No automatic retries** inside the client.
- **Local validation** covers only stable rules (`> 0`, lengths, slip size and type). Limits the server may change, such as minimum and maximum amounts, stay on the server.
- **Tests:** every endpoint or behaviour change gets one in `tests/`, using payloads from the docs. Never put real keys, account numbers or customer data in them.
- **Version:** bump `Cargo.toml` and `Cargo.lock` with each change to the published crate. Before 1.0, a breaking change bumps the minor version; anything else bumps the patch.
- **Docs:** when public behaviour changes, update the doc comments, `README.md` and this file together.
