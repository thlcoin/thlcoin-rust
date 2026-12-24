//! String enums used by the API: order statuses, machine-readable error codes
//! and webhook event names.
//!
//! Every enum keeps an `Other(String)` variant so a value added on the server
//! side later never breaks deserialization.

macro_rules! string_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident => $s:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
            /// A value this crate does not know yet (kept verbatim).
            Other(String),
        }

        impl $name {
            /// The wire value, e.g. `"completed"`.
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $s, )*
                    Self::Other(s) => s,
                }
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                match s {
                    $( $s => Self::$variant, )*
                    other => Self::Other(other.to_owned()),
                }
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self::from(s.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = std::convert::Infallible;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Ok(Self::from(s))
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Ok(Self::from(s))
            }
        }
    };
}

string_enum! {
    /// Status of a buy or sell order.
    ///
    /// Buy: `waiting_payment → (verifying | review) → completed`, or `rejected`
    /// (re-upload allowed) / `cancelled`.
    /// Sell: `active → locked → completed`, or `rejected` (lock kept, staker
    /// retries) / `cancelled`.
    pub enum OrderStatus {
        /// Buy: waiting for the customer to transfer and upload a slip.
        WaitingPayment => "waiting_payment",
        /// Buy: Bangkok Bank slip just transferred; re-checked automatically in ~1 min.
        Verifying => "verifying",
        /// Buy: sent to staff for manual review.
        Review => "review",
        /// Sell: listed on the marketplace, waiting for a staker.
        Active => "active",
        /// Sell: a staker locked it and is paying (10 minute timeout).
        Locked => "locked",
        /// Slip failed verification.
        Rejected => "rejected",
        /// Finished successfully.
        Completed => "completed",
        /// Cancelled (timeout, by you, or by an admin).
        Cancelled => "cancelled",
    }
}

impl OrderStatus {
    /// `completed` or `cancelled`. Note that a buy order the server reported
    /// as cancelled can still come back as completed (see
    /// [`WebhookOrder::reopened`](crate::webhook::WebhookOrder::reopened)).
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

string_enum! {
    /// Machine-readable error codes, from the `code` field of error bodies
    /// and the `error_code` field of slip confirmation responses.
    pub enum ErrorCode {
        AmountTooSmall => "AMOUNT_TOO_SMALL",
        AmountBelowMin => "AMOUNT_BELOW_MIN",
        AmountAboveMax => "AMOUNT_ABOVE_MAX",
        PriceNotAllowed => "PRICE_NOT_ALLOWED",
        AmountMismatch => "AMOUNT_MISMATCH",
        BuyAmountBelowMin => "BUY_AMOUNT_BELOW_MIN",
        InsufficientBalance => "INSUFFICIENT_BALANCE",
        AccountNotLinked => "ACCOUNT_NOT_LINKED",
        FeeExceedsAmount => "FEE_EXCEEDS_AMOUNT",
        NoLiquidity => "NO_LIQUIDITY",
        BankInfoRequired => "BANK_INFO_REQUIRED",
        BankAccountBanned => "BANK_ACCOUNT_BANNED",
        OrderNotFound => "ORDER_NOT_FOUND",
        NotOwner => "NOT_OWNER",
        OrderNotCancelable => "ORDER_NOT_CANCELABLE",
        NotSellOrder => "NOT_SELL_ORDER",
        UnsupportedFileType => "UNSUPPORTED_FILE_TYPE",
        FileTooLarge => "FILE_TOO_LARGE",
        SlipInvalidImage => "SLIP_INVALID_IMAGE",
        SwapInProgress => "SWAP_IN_PROGRESS",
        ChainNotEnabled => "CHAIN_NOT_ENABLED",
        WalletOwnerLoginRequired => "WALLET_OWNER_LOGIN_REQUIRED",
        Trc20FeeUnavailable => "TRC20_FEE_UNAVAILABLE",
        /// The payer's account is banned: refused on `POST /buy`, or the order is
        /// cancelled when the slip shows a banned sender.
        SenderAccountBanned => "SENDER_ACCOUNT_BANNED",
        /// This account must send `senderBank` and `senderAccount` with every buy
        /// (see [`BuyRequest::sender`](crate::BuyRequest::sender)).
        SenderRequired => "SENDER_REQUIRED",
        /// Today's volume for this account plus this order exceeds the daily cap.
        VolumeCapExceeded => "VOLUME_CAP_EXCEEDED",
        /// Orders for this bank are closed right now (schedule or slip checker outage).
        BankNotAccepted => "BANK_NOT_ACCEPTED",
        NewAccountNotAccepted => "NEW_ACCOUNT_NOT_ACCEPTED",
        // Slip verification (`error_code` on /confirm)
        AccountMismatch => "ACCOUNT_MISMATCH",
        AmountAndAccountMismatch => "AMOUNT_AND_ACCOUNT_MISMATCH",
        DuplicateSlip => "DUPLICATE_SLIP",
        SlipUnreadable => "SLIP_UNREADABLE",
        SlipPending => "SLIP_PENDING",
        ProviderError => "PROVIDER_ERROR",
        SenderAccountMismatch => "SENDER_ACCOUNT_MISMATCH",
        TooManySlips => "TOO_MANY_SLIPS",
        InternalError => "INTERNAL_ERROR",
    }
}

string_enum! {
    /// Webhook event name (`event` field / `X-Webhook-Event` header).
    pub enum WebhookEventType {
        /// Bangkok Bank slip; auto re-check in progress, not final.
        OrderVerifying => "order.verifying",
        /// The event that actually credits THL.
        OrderCompleted => "order.completed",
        OrderRejected => "order.rejected",
        OrderCancelled => "order.cancelled",
        /// Informational: an admin changed the buy amount to match the slip.
        /// The credit still arrives as a later `order.completed`.
        OrderAdjusted => "order.adjusted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_known_and_unknown_values() {
        let s: OrderStatus = serde_json::from_str("\"waiting_payment\"").unwrap();
        assert_eq!(s, OrderStatus::WaitingPayment);
        let s: OrderStatus = serde_json::from_str("\"frozen\"").unwrap();
        assert_eq!(s, OrderStatus::Other("frozen".into()));
        assert_eq!(serde_json::to_string(&s).unwrap(), "\"frozen\"");
        assert_eq!(ErrorCode::from("NO_LIQUIDITY"), ErrorCode::NoLiquidity);
        assert_eq!(
            WebhookEventType::OrderAdjusted.to_string(),
            "order.adjusted"
        );
    }
}
