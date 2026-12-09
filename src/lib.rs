//! Unofficial async client for the THL Coin web API v2 (`/api/v2`).
//!
//! Money flows THB ⇄ THL ⇄ USDT. This crate covers the documented web role
//! endpoints: wallet/fees/banks, buy orders (deposit THB, receive THL) with
//! slip upload, sell orders (withdraw THL to a bank account), and webhook
//! signature checks. All amounts are [`rust_decimal::Decimal`], never `f64`.
//!
//! ```no_run
//! use rust_decimal::Decimal;
//! use thlcoin::{BuyRequest, Client, ConfirmOutcome, Slip};
//!
//! # async fn run() -> thlcoin::Result<()> {
//! let client = Client::new("https://thlcoin.com", std::env::var("THLCOIN_API_KEY").unwrap())?;
//!
//! let order = client
//!     .create_buy(&BuyRequest::new(Decimal::from(100)).refer_id("cust-42"))
//!     .await?;
//! println!("transfer {} THB to {:?}", order.amount_thb, order.bank.account_number);
//!
//! let slip = Slip::from_path("slip.jpg").await?;
//! let res = client.confirm_order(&order.order_id, vec![slip]).await?;
//! match res.outcome() {
//!     ConfirmOutcome::Verified => println!("credited {:?} THL", res.receive_thl),
//!     ConfirmOutcome::Rejected => println!("rejected: {:?}", res.remark),
//!     other => println!("{other:?}: poll get_order or wait for the webhook"),
//! }
//! # Ok(()) }
//! ```

mod account;
mod buy;
mod client;
pub mod codes;
mod error;
mod model;
mod sell;
pub mod slip;
pub mod webhook;

pub use account::{Bank, Fees, Wallet};
pub use buy::{
    BuyOrderCreated, BuyRequest, ConfirmOutcome, ConfirmResponse, ListOrders, MAX_SENDER_FIELD_LEN,
    Order, OrderPage, SlipChecks,
};
pub use client::{Client, DEFAULT_TIMEOUT};
pub use codes::{ErrorCode, OrderStatus, WebhookEventType};
pub use error::{ApiError, Error, Result};
pub use model::{BankAccount, CustomerBank, MAX_REFER_ID_LEN, MessageResponse, Sender};
pub use sell::{SellOrder, SellOrderCreated, SellRequest};
pub use slip::Slip;

pub use rust_decimal::Decimal;
