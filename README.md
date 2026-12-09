# thlcoin-rust

Unofficial async Rust client for the THL Coin API v2: deposits (buy THL), withdrawals (sell THL), slip upload and webhook signature checks. Money as Decimal, never f64.

## Coverage

Every endpoint in the web-role API docs (`/api/v2`):

| Endpoint | Method |
| --- | --- |
| `GET /wallet` | `Client::wallet` |
| `GET /fees` | `Client::fees` |
| `GET /banks` | `Client::banks` |
| `POST /buy` | `Client::create_buy` |
| `POST /orders/{id}/confirm` (multipart, 1–5 slips) | `Client::confirm_order` |
| `GET /orders/{id}` | `Client::get_order` |
| `GET /orders?page&limit` / `?orderId` | `Client::list_orders`, `list_all_orders`, `find_order` |
| `POST /orders/{id}/cancel` | `Client::cancel_order` |
| `POST /sell` | `Client::create_sell` |
| `GET /sell/{id}` | `Client::get_sell` |
| `GET /sell/by-refer?refer_id=` | `Client::get_sell_by_refer` |
| `GET /sell` | `Client::list_sells` |
| `DELETE /sell/{id}` | `Client::cancel_sell` |
| Webhook (`X-Webhook-Signature`) | `webhook::verify_signature`, `webhook::parse` |

`/swap` is mentioned in the docs but its request format is not documented, so it is not wrapped yet.

## Usage

```toml
[dependencies]
thlcoin = { git = "https://github.com/thlcoin/thlcoin-rust" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

### Buy (deposit)

```rust
use thlcoin::{BuyRequest, Client, ConfirmOutcome, Decimal, Slip};

let client = Client::new("https://thlcoin.com", std::env::var("THLCOIN_API_KEY")?)?;

let order = client
    .create_buy(&BuyRequest::new(Decimal::from(100)).refer_id("cust-42").sender("KBANK", "9876543210"))
    .await?;
// Show order.bank (account + optional QR) and order.amount_thb to the customer,
// or hand them order.embed_url.

let res = client.confirm_order(&order.order_id, vec![Slip::from_path("slip.jpg").await?]).await?;
match res.outcome() {
    ConfirmOutcome::Verified => { /* THL credited */ }
    ConfirmOutcome::Verifying | ConfirmOutcome::PendingReview => { /* wait: poll get_order or webhook */ }
    ConfirmOutcome::Rejected => { /* show res.remark, let them upload another slip */ }
    ConfirmOutcome::Cancelled => { /* sender mismatch; order is closed */ }
}
```

Slip verdicts (HTTP 400 with `verified: false`) come back as `Ok(ConfirmResponse)`; other failures are `Err(Error::Api)` with a typed `ErrorCode`.

### Sell (withdraw)

```rust
use thlcoin::SellRequest;

let req = SellRequest::new(Decimal::from(500), "SCB", "1234567890", "John Doe").refer_id("wd-0001");
let sell = client.create_sell(&req).await?; // retry with the same refer_id after a timeout
let status = client.get_sell(&sell.order_id).await?.status;
```

### Webhooks

```rust
use thlcoin::webhook;

// raw_body: the exact bytes received; header: X-Webhook-Signature
let event = webhook::parse(secret.as_bytes(), &raw_body, header)?;
if event.is_credit() {
    // apply once per event.order.order_id, using event.order.amount_thl.
    // Accept event.order.reopened == true even if you already marked it cancelled.
}
```

### Errors

```rust
match client.create_buy(&req).await {
    Err(e) if e.code() == Some(&thlcoin::ErrorCode::NoLiquidity) => { /* retry later */ }
    Err(e) if e.code() == Some(&thlcoin::ErrorCode::BankNotAccepted) => { /* ask for another bank */ }
    other => { /* ... */ }
}
```

## Notes from the API docs

- There is no sandbox. Test with small amounts.
- `POST /buy` has no idempotency key; the client never retries on its own. After a timeout, look the order up before trying again. `POST /sell` deduplicates by `refer_id`.
- Unpaid buy orders auto-cancel after 10 minutes; staker locks on sell orders time out after 10 minutes.
- Poll every 5–10 seconds at most, or use webhooks.

## Development

```bash
cargo test
cargo run --example quickstart   # needs THLCOIN_API_KEY; read-only
```
