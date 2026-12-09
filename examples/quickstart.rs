//! Read-only tour of the API: wallet, fees, banks, latest orders.
//!
//! ```bash
//! THLCOIN_BASE_URL=https://thlcoin.com THLCOIN_API_KEY=sk_web_... cargo run --example quickstart
//! ```
//!
//! Nothing here creates orders or moves money.

use thlcoin::{Client, ListOrders};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base = std::env::var("THLCOIN_BASE_URL").unwrap_or_else(|_| "https://thlcoin.com".into());
    let key = std::env::var("THLCOIN_API_KEY").map_err(|_| "set THLCOIN_API_KEY")?;
    let client = Client::new(&base, key)?;

    let w = client.wallet().await?;
    println!(
        "{}: {} THL, {:?} USDT",
        w.username, w.balance_thl, w.balance_usdt
    );

    let f = client.fees().await?;
    println!(
        "fees: buy {:?}% sell {:?}% swapRate {:?}",
        f.buy_fee_percent, f.sell_fee_percent, f.swap_rate
    );

    let banks = client.banks().await?;
    println!(
        "banks: {}",
        banks
            .iter()
            .map(|b| b.code.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );

    let page = client.list_orders(&ListOrders::page(1, 5)).await?;
    println!("buy orders: {} total", page.total);
    for o in page.orders {
        println!("  {} {} {} THL", o.order_id, o.status, o.amount_thl);
    }

    for s in client.list_sells().await?.into_iter().take(5) {
        println!("  sell {} {} {} THL", s.order_id, s.status, s.amount_thl);
    }
    Ok(())
}
