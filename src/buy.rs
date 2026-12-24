//! Step 2: buy THL (customer deposits THB, you receive THL).
//!
//! Flow: [`Client::create_buy`] → customer transfers to `bank` →
//! [`Client::confirm_order`] with the slip → poll [`Client::get_order`] or
//! wait for the webhook.

use chrono::{DateTime, Utc};
use reqwest::{Method, StatusCode};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    Client, Error, ErrorCode, OrderStatus, Result,
    client::decode,
    error::ApiError,
    model::{
        BankAccount, CustomerBank, MAX_REFER_ID_LEN, MessageResponse, Sender, check_amount,
        check_len, check_order_id,
    },
    slip::{MAX_SLIPS_PER_CONFIRM, Slip},
};

/// Maximum length of `senderBank` / `senderAccount`.
pub const MAX_SENDER_FIELD_LEN: usize = 64;

/// Body of `POST /api/v2/buy`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BuyRequest {
    /// THL to buy. The server enforces a minimum of 100 THB
    /// (`BUY_AMOUNT_BELOW_MIN`) and a maximum of 100,000 THB
    /// (`AMOUNT_ABOVE_MAX`) per order; only `> 0` is checked locally.
    #[serde(rename = "amountThl", serialize_with = "crate::model::num::serialize")]
    pub amount_thl: Decimal,
    /// Your own reference (≤ 128 chars), echoed in every webhook.
    #[serde(rename = "refer_id", skip_serializing_if = "Option::is_none")]
    pub refer_id: Option<String>,
    /// Payer's bank code from `GET /banks`; must be paired with `sender_account`.
    #[serde(rename = "senderBank", skip_serializing_if = "Option::is_none")]
    pub sender_bank: Option<String>,
    /// Payer's full account number; must be paired with `sender_bank`.
    #[serde(rename = "senderAccount", skip_serializing_if = "Option::is_none")]
    pub sender_account: Option<String>,
}

impl BuyRequest {
    pub fn new(amount_thl: Decimal) -> Self {
        Self {
            amount_thl,
            refer_id: None,
            sender_bank: None,
            sender_account: None,
        }
    }

    /// Sets `refer_id` (e.g. the customer's account, so a late slip can be
    /// matched to the right pending order).
    pub fn refer_id(mut self, refer_id: impl Into<String>) -> Self {
        self.refer_id = Some(refer_id.into());
        self
    }

    /// Declares who will pay. The slip's sender is then checked against it
    /// and a mismatch cancels the order (`SENDER_ACCOUNT_MISMATCH`).
    ///
    /// Optional for most accounts; where it is mandatory, leaving it out
    /// fails with `SENDER_REQUIRED`.
    pub fn sender(
        mut self,
        bank_code: impl Into<String>,
        account_number: impl Into<String>,
    ) -> Self {
        self.sender_bank = Some(bank_code.into());
        self.sender_account = Some(account_number.into());
        self
    }

    /// Local checks mirroring the documented rules.
    pub fn validate(&self) -> Result<()> {
        check_amount(self.amount_thl)?;
        if let Some(r) = &self.refer_id {
            check_len("refer_id", r, MAX_REFER_ID_LEN)?;
        }
        match (&self.sender_bank, &self.sender_account) {
            (None, None) => {}
            (Some(b), Some(a)) => {
                check_len("senderBank", b, MAX_SENDER_FIELD_LEN)?;
                check_len("senderAccount", a, MAX_SENDER_FIELD_LEN)?;
            }
            _ => {
                return Err(Error::InvalidRequest(
                    "senderBank and senderAccount must be sent together".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Response of `POST /api/v2/buy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuyOrderCreated {
    #[serde(default)]
    pub message: Option<String>,
    pub order_id: String,
    #[serde(rename = "refer_id", default)]
    pub refer_id: Option<String>,
    /// THB the customer must transfer — exactly this amount.
    pub amount_thb: Decimal,
    pub amount_thl: Decimal,
    #[serde(default)]
    pub fee_percent: Option<Decimal>,
    #[serde(default)]
    pub fee_thl: Option<Decimal>,
    /// THL credited after fees.
    #[serde(default)]
    pub receive_thl: Option<Decimal>,
    /// Account to transfer to.
    pub bank: BankAccount,
    #[serde(default)]
    pub sender: Option<Sender>,
    #[serde(default)]
    pub next_step: Option<String>,
    /// Hosted payment page for this order (link or `<iframe>`), if enabled.
    #[serde(default)]
    pub embed_url: Option<String>,
}

/// A buy order (`GET /orders/{id}` and items of `GET /orders`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub order_id: String,
    #[serde(rename = "type", default)]
    pub order_type: Option<String>,
    pub status: OrderStatus,
    /// Not listed in the docs for buy orders; `None` when the server omits it.
    #[serde(rename = "refer_id", default)]
    pub refer_id: Option<String>,
    #[serde(default)]
    pub amount_thb: Option<Decimal>,
    pub amount_thl: Decimal,
    #[serde(default)]
    pub receive_thl: Option<Decimal>,
    #[serde(default)]
    pub fee_percent: Option<Decimal>,
    #[serde(default)]
    pub fee_thl: Option<Decimal>,
    /// Staker username (reference only).
    #[serde(default)]
    pub counterparty: Option<String>,
    /// Staker account the customer pays to.
    #[serde(default)]
    pub bank: Option<BankAccount>,
    /// Payer read from the slip; `None` until known.
    #[serde(default)]
    pub customer_bank: Option<CustomerBank>,
    /// Payer you declared on `POST /buy`.
    #[serde(default)]
    pub sender: Option<Sender>,
    #[serde(default)]
    pub paid_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    /// First slip.
    #[serde(default)]
    pub slip_url: Option<String>,
    /// All slips, in order (empty until a slip is attached).
    #[serde(default)]
    pub slip_urls: Vec<String>,
    /// Fields this crate does not model (e.g. `slipUrl2`, `slipUrl3`, ...).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Query for `GET /api/v2/orders`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ListOrders {
    /// 1-based page (server default 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Page size, 1–100 (server default 20).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Look up one order by id.
    #[serde(rename = "orderId", skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
}

impl ListOrders {
    pub fn page(page: u32, limit: u32) -> Self {
        Self {
            page: Some(page),
            limit: Some(limit),
            order_id: None,
        }
    }

    pub fn by_order_id(order_id: impl Into<String>) -> Self {
        Self {
            order_id: Some(order_id.into()),
            ..Self::default()
        }
    }

    fn validate(&self) -> Result<()> {
        if self.page == Some(0) {
            return Err(Error::InvalidRequest("page starts at 1".into()));
        }
        if self.limit.is_some_and(|l| !(1..=100).contains(&l)) {
            return Err(Error::InvalidRequest(
                "limit must be between 1 and 100".into(),
            ));
        }
        Ok(())
    }
}

/// One page of `GET /api/v2/orders`, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderPage {
    #[serde(default)]
    pub page: u32,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub total_pages: u32,
    pub orders: Vec<Order>,
}

/// `checks` of a slip confirmation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlipChecks {
    #[serde(default)]
    pub amount_match: bool,
    #[serde(default)]
    pub account_match: bool,
    #[serde(default)]
    pub not_duplicate: bool,
}

/// Result of `POST /api/v2/orders/{id}/confirm`.
///
/// Returned for HTTP 200 **and** for the HTTP 400 "slip did not pass" bodies
/// (those carry `verified: false` plus `error_code`), so you can branch on
/// [`ConfirmResponse::outcome`] without digging into errors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmResponse {
    /// HTTP status of the response (200 or 400).
    #[serde(skip)]
    pub http_status: u16,
    #[serde(default)]
    pub message: Option<String>,
    pub verified: bool,
    /// Single-slip upload.
    #[serde(default)]
    pub slip_url: Option<String>,
    /// Multi-slip upload.
    #[serde(default)]
    pub slip_urls: Vec<String>,
    #[serde(default)]
    pub checks: Option<SlipChecks>,
    #[serde(default)]
    pub amount_thl: Option<Decimal>,
    #[serde(default)]
    pub fee_percent: Option<Decimal>,
    #[serde(default)]
    pub fee_thl: Option<Decimal>,
    #[serde(default)]
    pub receive_thl: Option<Decimal>,
    #[serde(default)]
    pub trans_ref: Option<String>,
    #[serde(default)]
    pub trans_refs: Vec<String>,
    /// Transfer time read from the slip.
    #[serde(default)]
    pub slip_date_time: Option<DateTime<Utc>>,
    #[serde(default)]
    pub slip_count: Option<u32>,
    #[serde(default)]
    pub slip_amount_total: Option<Decimal>,
    #[serde(default)]
    pub slip_amount: Option<Decimal>,
    #[serde(default)]
    pub order_amount: Option<Decimal>,
    #[serde(default)]
    pub slip_receiver_account: Option<String>,
    /// Set when the slip did not pass.
    #[serde(rename = "error_code", default)]
    pub error_code: Option<ErrorCode>,
    #[serde(rename = "error_message", default)]
    pub error_message: Option<String>,
    /// Thai explanation, safe to show to the end user.
    #[serde(default)]
    pub remark: Option<String>,
    /// For `DUPLICATE_SLIP`: the order that used this slip first.
    #[serde(default)]
    pub duplicate_order_id: Option<String>,
    /// The server's `cancelled` flag, as sent. Prefer
    /// [`ConfirmResponse::outcome`], which also recognises the error codes
    /// that cancel an order.
    #[serde(default)]
    pub cancelled: bool,
    /// Waiting on an automatic re-check or staff; do not re-upload.
    #[serde(default)]
    pub pending_review: bool,
    /// Bangkok Bank slip, auto re-check in ~1 min.
    #[serde(default)]
    pub verifying: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a [`ConfirmResponse`] means for your flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmOutcome {
    /// Slip passed; THL credited. Status is `completed`.
    Verified,
    /// Bangkok Bank slip; auto re-check in ~1 min. Poll or wait for webhook.
    Verifying,
    /// Sent to staff (provider outage or unreadable slip in a batch). Do not re-upload.
    PendingReview,
    /// Order was cancelled (sender mismatch or banned sender account). Do not
    /// re-upload; open a new order if needed.
    Cancelled,
    /// Slip did not pass (status `rejected`); upload a new one.
    Rejected,
}

impl ConfirmResponse {
    pub fn outcome(&self) -> ConfirmOutcome {
        if self.verified {
            ConfirmOutcome::Verified
        } else if self.cancelled {
            ConfirmOutcome::Cancelled
        } else if self.verifying {
            ConfirmOutcome::Verifying
        } else if self.pending_review {
            ConfirmOutcome::PendingReview
        } else if matches!(
            self.error_code,
            Some(ErrorCode::SenderAccountMismatch | ErrorCode::SenderAccountBanned)
        ) {
            // Documented to cancel the order, but the docs show no body for
            // the banned case, so do not depend on `cancelled` being there.
            ConfirmOutcome::Cancelled
        } else {
            ConfirmOutcome::Rejected
        }
    }

    /// All slip URLs, whether one or several were uploaded.
    pub fn all_slip_urls(&self) -> Vec<&str> {
        if self.slip_urls.is_empty() {
            self.slip_url.as_deref().into_iter().collect()
        } else {
            self.slip_urls.iter().map(String::as_str).collect()
        }
    }
}

impl Order {
    /// All slip URLs, whether one or several were attached.
    pub fn all_slip_urls(&self) -> Vec<&str> {
        if self.slip_urls.is_empty() {
            self.slip_url.as_deref().into_iter().collect()
        } else {
            self.slip_urls.iter().map(String::as_str).collect()
        }
    }
}

impl Client {
    /// `POST /api/v2/buy` — opens a buy order and returns the account to pay.
    ///
    /// There is no idempotency key for buys: on a timeout, look for the order
    /// in [`Client::list_orders`] (newest first) before retrying. Match on
    /// `amount_thl`, `created_at` and, if you declared one, `sender`: the docs
    /// do not list `refer_id` among the fields of a buy order, so
    /// [`Order::refer_id`] may be `None` even when you sent one.
    pub async fn create_buy(&self, req: &BuyRequest) -> Result<BuyOrderCreated> {
        req.validate()?;
        self.send(self.request(Method::POST, &["buy"]).json(req))
            .await
    }

    /// `POST /api/v2/orders/{orderId}/confirm` — uploads 1–5 slips
    /// (multipart field `slip`); with several, their total must match the
    /// order amount.
    ///
    /// Slip-verification failures (HTTP 400 with `verified: false`) come
    /// back as `Ok` — check [`ConfirmResponse::outcome`]. Other failures are
    /// [`Error::Api`].
    pub async fn confirm_order(&self, order_id: &str, slips: Vec<Slip>) -> Result<ConfirmResponse> {
        check_order_id(order_id)?;
        if slips.is_empty() || slips.len() > MAX_SLIPS_PER_CONFIRM {
            return Err(Error::InvalidRequest(format!(
                "send between 1 and {MAX_SLIPS_PER_CONFIRM} slips (got {})",
                slips.len()
            )));
        }
        let form = slips
            .into_iter()
            .fold(reqwest::multipart::Form::new(), |f, s| {
                f.part("slip", s.into_part())
            });
        let rb = self
            .request(Method::POST, &["orders", order_id, "confirm"])
            .multipart(form);
        let (status, body) = self.send_raw(rb).await?;

        let is_slip_verdict = status.is_success()
            || (status == StatusCode::BAD_REQUEST
                && serde_json::from_slice::<Value>(&body)
                    .ok()
                    .is_some_and(|v| v.get("verified").is_some_and(Value::is_boolean)));
        if !is_slip_verdict {
            return Err(ApiError::from_body(status, &body).into());
        }
        let mut resp: ConfirmResponse = decode(status, &body)?;
        resp.http_status = status.as_u16();
        Ok(resp)
    }

    /// `GET /api/v2/orders/{orderId}` — one buy order.
    pub async fn get_order(&self, order_id: &str) -> Result<Order> {
        check_order_id(order_id)?;
        self.send(self.request(Method::GET, &["orders", order_id]))
            .await
    }

    /// `GET /api/v2/orders` — one page of buy orders, newest first.
    pub async fn list_orders(&self, query: &ListOrders) -> Result<OrderPage> {
        query.validate()?;
        self.send(self.request(Method::GET, &["orders"]).query(query))
            .await
    }

    /// Walks every page of `GET /api/v2/orders` (100 per request).
    ///
    /// Orders created while paging can shift items between pages; dedupe by
    /// `order_id` if that matters to you.
    pub async fn list_all_orders(&self) -> Result<Vec<Order>> {
        let mut all = Vec::new();
        let mut page = 1;
        loop {
            let p = self.list_orders(&ListOrders::page(page, 100)).await?;
            let n = p.orders.len();
            all.extend(p.orders);
            if n == 0 || page >= p.total_pages {
                return Ok(all);
            }
            page += 1;
        }
    }

    /// Looks up a buy order through `GET /api/v2/orders?orderId=...`;
    /// `Ok(None)` when there is no such order.
    pub async fn find_order(&self, order_id: &str) -> Result<Option<Order>> {
        check_order_id(order_id)?;
        let page = self.list_orders(&ListOrders::by_order_id(order_id)).await?;
        Ok(page.orders.into_iter().find(|o| o.order_id == order_id))
    }

    /// `POST /api/v2/orders/{orderId}/cancel` — cancels an unfinished buy order.
    pub async fn cancel_order(&self, order_id: &str) -> Result<MessageResponse> {
        check_order_id(order_id)?;
        self.send(self.request(Method::POST, &["orders", order_id, "cancel"]))
            .await
    }
}
