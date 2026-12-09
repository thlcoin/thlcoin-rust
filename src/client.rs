use std::{fmt, sync::Arc, time::Duration};

use reqwest::{Method, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use url::Url;

use crate::error::{ApiError, Error, Result};

/// Default per-request timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Async client for the THL Coin web API v2 (`/api/v2`).
///
/// Cheap to clone; clones share the connection pool.
///
/// The client never retries on its own: the API has no idempotency keys for
/// buys, so a retried POST could open a second order.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: Arc<Url>,
    auth: Arc<str>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base.as_str())
            .field("api_key", &"<redacted>")
            .finish()
    }
}

impl Client {
    /// Creates a client for `base_url` (e.g. `https://thlcoin.com`) using an
    /// `sk_web_...` API key, with a 30 second timeout.
    pub fn new(base_url: &str, api_key: impl AsRef<str>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(concat!("thlcoin-rust/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Self::with_http_client(base_url, api_key, http)
    }

    /// Same as [`Client::new`] with your own `reqwest::Client` (timeouts,
    /// proxy, TLS settings...).
    pub fn with_http_client(
        base_url: &str,
        api_key: impl AsRef<str>,
        http: reqwest::Client,
    ) -> Result<Self> {
        let base =
            Url::parse(base_url).map_err(|e| Error::InvalidBaseUrl(format!("{base_url}: {e}")))?;
        if base.cannot_be_a_base() || !matches!(base.scheme(), "http" | "https") {
            return Err(Error::InvalidBaseUrl(format!(
                "{base_url}: must be an http(s) URL"
            )));
        }
        let key = api_key.as_ref().trim();
        if key.is_empty() {
            return Err(Error::InvalidRequest("API key is empty".into()));
        }
        Ok(Self {
            http,
            base: Arc::new(base),
            auth: Arc::from(format!("Bearer {key}")),
        })
    }

    /// The base URL this client talks to.
    pub fn base_url(&self) -> &Url {
        &self.base
    }

    /// `{base}/api/v2/{segments...}`, each segment percent-encoded.
    pub(crate) fn url(&self, segments: &[&str]) -> Url {
        let mut url = (*self.base).clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .expect("checked in constructor")
            .pop_if_empty()
            .extend(["api", "v2"])
            .extend(segments);
        url
    }

    pub(crate) fn request(&self, method: Method, segments: &[&str]) -> RequestBuilder {
        self.http
            .request(method, self.url(segments))
            .header(reqwest::header::AUTHORIZATION, &*self.auth)
            .header(reqwest::header::ACCEPT, "application/json")
    }

    /// Sends the request; success statuses decode into `T`, others become
    /// [`Error::Api`].
    pub(crate) async fn send<T: DeserializeOwned>(&self, rb: RequestBuilder) -> Result<T> {
        let (status, body) = self.send_raw(rb).await?;
        if !status.is_success() {
            return Err(ApiError::from_body(status, &body).into());
        }
        decode(status, &body)
    }

    pub(crate) async fn send_raw(&self, rb: RequestBuilder) -> Result<(StatusCode, Vec<u8>)> {
        let resp = rb.send().await?;
        let status = resp.status();
        let body = resp.bytes().await?;
        Ok((status, body.to_vec()))
    }
}

pub(crate) fn decode<T: DeserializeOwned>(status: StatusCode, body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|source| Error::Decode {
        status,
        source,
        body: String::from_utf8_lossy(body).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_urls_with_encoded_segments_and_prefix() {
        let c = Client::new("https://example.com", "sk_web_a_b").unwrap();
        assert_eq!(
            c.url(&["orders", "a/b?c", "confirm"]).as_str(),
            "https://example.com/api/v2/orders/a%2Fb%3Fc/confirm"
        );
        let c = Client::new("https://example.com/proxy/", "k").unwrap();
        assert_eq!(
            c.url(&["wallet"]).as_str(),
            "https://example.com/proxy/api/v2/wallet"
        );
    }

    #[test]
    fn rejects_bad_config_and_hides_key() {
        assert!(matches!(
            Client::new("not a url", "k"),
            Err(Error::InvalidBaseUrl(_))
        ));
        assert!(matches!(
            Client::new("mailto:x@y.z", "k"),
            Err(Error::InvalidBaseUrl(_))
        ));
        assert!(matches!(
            Client::new("https://x.y", "  "),
            Err(Error::InvalidRequest(_))
        ));
        let dbg = format!("{:?}", Client::new("https://x.y", "sk_web_secret").unwrap());
        assert!(!dbg.contains("secret"));
    }
}
