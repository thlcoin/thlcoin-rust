//! Shapes shared by buy and sell orders.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::Error;

/// A bank account as returned by the API (`bank` object).
///
/// * Buy: the staker account the customer pays **to** (with an optional QR image).
/// * Sell: your own receiving account (`qr_url` is always `None`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BankAccount {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub account_number: Option<String>,
    #[serde(default)]
    pub account_name: Option<String>,
    /// Public QR code image for this account (buy only). Show the account
    /// number next to it, since it may be `None`.
    #[serde(default)]
    pub qr_url: Option<String>,
}

/// `customerBank`: the payer read from the slip (buy), or your own receiving
/// account (sell).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerBank {
    #[serde(default)]
    pub account_number: Option<String>,
    #[serde(default)]
    pub account_name: Option<String>,
}

/// `sender`: the payer you declared on `POST /buy` (`senderBank` / `senderAccount`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sender {
    #[serde(default)]
    pub bank: Option<String>,
    #[serde(default)]
    pub account_number: Option<String>,
}

/// `{ "message": "..." }` returned by cancel endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageResponse {
    #[serde(default)]
    pub message: String,
}

/// Maximum length of `refer_id`.
pub const MAX_REFER_ID_LEN: usize = 128;

pub(crate) fn check_amount(amount: Decimal) -> Result<(), Error> {
    if amount <= Decimal::ZERO {
        return Err(Error::InvalidRequest(format!(
            "amountThl must be greater than 0 (got {amount})"
        )));
    }
    Ok(())
}

pub(crate) fn check_len(field: &str, value: &str, max: usize) -> Result<(), Error> {
    if value.trim().is_empty() {
        return Err(Error::InvalidRequest(format!("{field} must not be empty")));
    }
    if value.chars().count() > max {
        return Err(Error::InvalidRequest(format!(
            "{field} must be at most {max} characters"
        )));
    }
    Ok(())
}

pub(crate) fn check_order_id(order_id: &str) -> Result<(), Error> {
    if order_id.trim().is_empty() {
        return Err(Error::InvalidRequest("orderId must not be empty".into()));
    }
    Ok(())
}

/// Serializes a `Decimal` as a JSON number: whole values as integers
/// (`100`), others as the shortest float (`100.25`).
pub(crate) mod num {
    use rust_decimal::{Decimal, prelude::ToPrimitive};
    use serde::{Serializer, ser::Error};

    pub fn serialize<S: Serializer>(d: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        if d.fract().is_zero() {
            if let Some(i) = d.to_i64() {
                return s.serialize_i64(i);
            }
        }
        let f = d
            .to_f64()
            .ok_or_else(|| S::Error::custom(format!("{d} does not fit in a JSON number")))?;
        s.serialize_f64(f)
    }

    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(d: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
            match d {
                Some(d) => super::serialize(d, s),
                None => s.serialize_none(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    #[derive(serde::Serialize)]
    struct W(#[serde(with = "super::num")] Decimal);

    #[test]
    fn decimals_serialize_as_plain_numbers() {
        assert_eq!(
            serde_json::to_string(&W(Decimal::from(100))).unwrap(),
            "100"
        );
        assert_eq!(
            serde_json::to_string(&W("100.00".parse().unwrap())).unwrap(),
            "100"
        );
        assert_eq!(
            serde_json::to_string(&W("1500.50".parse().unwrap())).unwrap(),
            "1500.5"
        );
        assert_eq!(
            serde_json::to_string(&W("12.345678".parse().unwrap())).unwrap(),
            "12.345678"
        );
    }
}
