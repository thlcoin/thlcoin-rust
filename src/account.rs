//! Step 1 of the integration: wallet balance, fees and supported banks.

use chrono::{DateTime, Utc};
use reqwest::Method;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{Client, Result};

/// `GET /api/v2/wallet`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wallet {
    pub username: String,
    pub balance_thl: Decimal,
    /// BEP20 USDT balance; `None` when the chain could not be read.
    #[serde(default)]
    pub balance_usdt: Option<Decimal>,
    /// Custodial BSC wallet address; `None` when the chain could not be read.
    #[serde(default)]
    pub usdt_address: Option<String>,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}

/// `GET /api/v2/fees`. Percentages are of the order amount; values depend
/// on system and per-user configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fees {
    #[serde(default)]
    pub buy_fee_percent: Option<Decimal>,
    #[serde(default)]
    pub staker_buy_commission_percent: Option<Decimal>,
    #[serde(default)]
    pub sell_fee_percent: Option<Decimal>,
    /// THL per 1 USDT (reference rate for swaps; unrelated to the sell price).
    #[serde(default)]
    pub swap_rate: Option<Decimal>,
    #[serde(default)]
    pub swap_fee_percent: Option<Decimal>,
}

/// One entry of `GET /api/v2/banks`. Pass `code` (or `name_th`) as the
/// sell `bankName`, or `code` as the buy `senderBank`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bank {
    pub code: String,
    #[serde(default)]
    pub name_th: Option<String>,
    #[serde(default)]
    pub name_en: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub sort_order: Option<i64>,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct BanksResponse {
    banks: Vec<Bank>,
}

impl Client {
    /// `GET /api/v2/wallet` — THL balance plus custodial USDT wallet.
    pub async fn wallet(&self) -> Result<Wallet> {
        self.send(self.request(Method::GET, &["wallet"])).await
    }

    /// `GET /api/v2/fees` — buy/sell fee percentages and the swap rate.
    pub async fn fees(&self) -> Result<Fees> {
        self.send(self.request(Method::GET, &["fees"])).await
    }

    /// `GET /api/v2/banks` — enabled banks, sorted by `sort_order`.
    pub async fn banks(&self) -> Result<Vec<Bank>> {
        let mut banks = self
            .send::<BanksResponse>(self.request(Method::GET, &["banks"]))
            .await?
            .banks;
        banks.sort_by_key(|b| b.sort_order.unwrap_or(i64::MAX));
        Ok(banks)
    }
}
