//! Step 3: sell THL (withdraw THB to a bank account).
//!
//! Flow: [`Client::create_sell`] (THL locked) → `active` on the marketplace →
//! a staker locks it (`locked`) and pays → slip verified → `completed`.
//! Cancel with [`Client::cancel_sell`] while still `active`.

use chrono::{DateTime, Utc};
use reqwest::Method;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    Client, OrderStatus, Result,
    model::{
        BankAccount, CustomerBank, MAX_REFER_ID_LEN, MessageResponse, check_amount, check_len,
        check_order_id,
    },
};

/// Body of `POST /api/v2/sell`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SellRequest {
    /// THL to sell (server: min 200, max 100,000 THB per order).
    #[serde(rename = "amountThl", serialize_with = "crate::model::num::serialize")]
    pub amount_thl: Decimal,
    /// THB per THL. Currently fixed at 1; leave `None` (any other value is
    /// rejected with `PRICE_NOT_ALLOWED`).
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::model::num::option::serialize"
    )]
    pub price: Option<Decimal>,
    /// Bank `code` or `nameTh` from `GET /banks`.
    #[serde(rename = "bankName")]
    pub bank_name: String,
    #[serde(rename = "bankAccount")]
    pub bank_account: String,
    #[serde(rename = "bankAccountName")]
    pub bank_account_name: String,
    /// Your reference (≤ 128 chars), **also the idempotency key**: use a new
    /// value per withdrawal, and resend the same value after a timeout to get
    /// the existing order back (`duplicate: true`) instead of a new one.
    #[serde(rename = "refer_id", skip_serializing_if = "Option::is_none")]
    pub refer_id: Option<String>,
}

impl SellRequest {
    pub fn new(
        amount_thl: Decimal,
        bank_name: impl Into<String>,
        bank_account: impl Into<String>,
        bank_account_name: impl Into<String>,
    ) -> Self {
        Self {
            amount_thl,
            price: None,
            bank_name: bank_name.into(),
            bank_account: bank_account.into(),
            bank_account_name: bank_account_name.into(),
            refer_id: None,
        }
    }

    pub fn refer_id(mut self, refer_id: impl Into<String>) -> Self {
        self.refer_id = Some(refer_id.into());
        self
    }

    pub fn price(mut self, price: Decimal) -> Self {
        self.price = Some(price);
        self
    }

    /// Local checks mirroring the documented rules.
    pub fn validate(&self) -> Result<()> {
        check_amount(self.amount_thl)?;
        check_len("bankName", &self.bank_name, usize::MAX)?;
        check_len("bankAccount", &self.bank_account, usize::MAX)?;
        check_len("bankAccountName", &self.bank_account_name, usize::MAX)?;
        if let Some(r) = &self.refer_id {
            check_len("refer_id", r, MAX_REFER_ID_LEN)?;
        }
        Ok(())
    }
}

/// Response of `POST /api/v2/sell`, including the duplicate case (HTTP 200
/// with `duplicate: true`, no new order and no extra THL locked).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SellOrderCreated {
    #[serde(default)]
    pub message: Option<String>,
    pub order_id: String,
    #[serde(rename = "refer_id", default)]
    pub refer_id: Option<String>,
    /// Present on duplicate responses.
    #[serde(default)]
    pub status: Option<OrderStatus>,
    #[serde(default)]
    pub price: Option<Decimal>,
    pub amount_thl: Decimal,
    #[serde(default)]
    pub total_thb: Option<Decimal>,
    #[serde(default)]
    pub fee_percent: Option<Decimal>,
    #[serde(default)]
    pub fee_thl: Option<Decimal>,
    /// THL locked in your wallet (amount + fee).
    #[serde(default)]
    pub locked_thl: Option<Decimal>,
    #[serde(default)]
    pub next_step: Option<String>,
    /// `true` when an existing order was returned instead of creating one.
    #[serde(default)]
    pub duplicate: bool,
    /// `"refer_id"` (same refer_id) or `"recent_identical"` (same account and
    /// amount within 10 seconds; `refer_id` is then the original order's).
    #[serde(default)]
    pub duplicate_reason: Option<String>,
}

/// A sell order (`GET /sell/{id}`, `GET /sell/by-refer`, items of `GET /sell`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SellOrder {
    pub order_id: String,
    #[serde(rename = "refer_id", default)]
    pub refer_id: Option<String>,
    pub status: OrderStatus,
    pub amount_thl: Decimal,
    #[serde(default)]
    pub amount_thb: Option<Decimal>,
    #[serde(default)]
    pub locked_thl: Option<Decimal>,
    #[serde(default)]
    pub fee_percent: Option<Decimal>,
    #[serde(default)]
    pub fee_thl: Option<Decimal>,
    /// Staker username; `None` until someone takes the order.
    #[serde(default)]
    pub counterparty: Option<String>,
    /// Your receiving account.
    #[serde(default)]
    pub bank: Option<BankAccount>,
    #[serde(default)]
    pub customer_bank: Option<CustomerBank>,
    /// First slip uploaded by the staker.
    #[serde(default)]
    pub slip_url: Option<String>,
    /// All staker slips (large orders may be paid in several transfers).
    #[serde(default)]
    pub slip_urls: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub locked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub expire_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub paid_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    /// Fields this crate does not model (e.g. `slipUrl2`, ...).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SellOrder {
    /// All slip URLs, whether one or several were attached.
    pub fn all_slip_urls(&self) -> Vec<&str> {
        if self.slip_urls.is_empty() {
            self.slip_url.as_deref().into_iter().collect()
        } else {
            self.slip_urls.iter().map(String::as_str).collect()
        }
    }
}

#[derive(Deserialize)]
struct SellList {
    orders: Vec<SellOrder>,
}

#[derive(Serialize)]
struct ByRefer<'a> {
    refer_id: &'a str,
}

impl Client {
    /// `POST /api/v2/sell` — opens a sell order and locks the THL.
    ///
    /// Safe to retry with the same `refer_id` after a timeout.
    pub async fn create_sell(&self, req: &SellRequest) -> Result<SellOrderCreated> {
        req.validate()?;
        self.send(self.request(Method::POST, &["sell"]).json(req))
            .await
    }

    /// `GET /api/v2/sell/{orderId}` — status, staker and slips.
    pub async fn get_sell(&self, order_id: &str) -> Result<SellOrder> {
        check_order_id(order_id)?;
        self.send(self.request(Method::GET, &["sell", order_id]))
            .await
    }

    /// `GET /api/v2/sell/by-refer?refer_id=...` — latest sell order with this
    /// `refer_id`; `Ok(None)` on 404.
    pub async fn get_sell_by_refer(&self, refer_id: &str) -> Result<Option<SellOrder>> {
        check_len("refer_id", refer_id, MAX_REFER_ID_LEN)?;
        let rb = self
            .request(Method::GET, &["sell", "by-refer"])
            .query(&ByRefer { refer_id });
        match self.send(rb).await {
            Ok(o) => Ok(Some(o)),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `GET /api/v2/sell` — all your sell orders, every status.
    pub async fn list_sells(&self) -> Result<Vec<SellOrder>> {
        Ok(self
            .send::<SellList>(self.request(Method::GET, &["sell"]))
            .await?
            .orders)
    }

    /// `DELETE /api/v2/sell/{orderId}` — cancels an `active` sell order and
    /// refunds the locked THL.
    pub async fn cancel_sell(&self, order_id: &str) -> Result<MessageResponse> {
        check_order_id(order_id)?;
        self.send(self.request(Method::DELETE, &["sell", order_id]))
            .await
    }
}
