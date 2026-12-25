//! Error taxonomy for `vuo-core`.
//!
//! Scope constraints shape this more than ergonomics.
//!
//! **§9.5: panics not safe failure mode.** Unwinding from Rust into Qt's C++
//! frames = undefined behaviour; every foreign-input path returns `Result`.
//! `clippy::unwrap_used`, `expect_used`, `panic`, `indexing_slicing` denied
//! workspace-wide.
//!
//! **§9.1: redact in error paths.** No `#[from] reqwest::Error` variant on
//! purpose: its `Display` embeds failing URL; as error source, leaks base-URL
//! userinfo through chain. Transport failures classified into [`TransportKind`]
//! at boundary, URL reduced to [`SafeUrl`] first.
//!
//! **§9.2: one bad entry must not stall sync.** [`Error::is_item_local`]
//! separates "this item malformed" from "whole operation failed": pull drops
//! one unparseable entry, carries on.

use std::fmt;

use crate::redact::SafeUrl;

/// Convenience alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Why a request never produced an HTTP response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// DNS failure, connection refused, unreachable network, or connection
    /// never established before deadline.
    ///
    /// Distinct from [`TransportKind::Timeout`] (server answered, then
    /// stalled). Different things to check: network/VPN vs server. reqwest
    /// reports connect timeout as both, so `classify` tests this first.
    Connect,
    /// TLS handshake failed, incl. certificate verification.
    ///
    /// §9.1: verification not optional, no toggle: always hard error. Private
    /// CA: user supplies that CA, no "trust anything" switch.
    Tls,
    /// A connect, read or overall-request deadline elapsed.
    Timeout,
    /// Body exceeded configured cap; read abandoned.
    ///
    /// Phone: unbounded `Vec<u8>` sized by untrusted `Content-Length` = OOM
    /// (§9.1).
    BodyTooLarge,
    /// A redirect was refused by policy: too many hops, a cross-origin jump,
    /// or a downgrade to plaintext (§9.1).
    RedirectRefused,
    /// Server redirects this same request to another address, not followed
    /// (§9.1). `detail` = address to enter instead.
    Moved,
    /// The request was cancelled by the caller.
    Cancelled,
    /// Anything else the HTTP stack reported.
    Other,
}

impl fmt::Display for TransportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            TransportKind::Connect => "could not reach the server",
            TransportKind::Tls => {
                "the server does not use https, or its certificate could not be verified. \
                 Your own CA certificate can be added in the settings"
            }
            TransportKind::Timeout => "timed out",
            TransportKind::BodyTooLarge => "response body exceeded the size cap",
            TransportKind::RedirectRefused => "redirect refused by policy",
            TransportKind::Moved => "the server redirects to another address",
            TransportKind::Cancelled => "cancelled",
            TransportKind::Other => "transport error",
        };
        f.write_str(s)
    }
}

fn transport_text(kind: TransportKind, endpoint: &SafeUrl, detail: &str) -> String {
    match kind {
        TransportKind::Moved => format!("the server redirects to {detail}. Use that address"),
        _ => format!("{kind} ({endpoint})"),
    }
}

/// Everything that can go wrong in `vuo-core`.
///
/// Rules: [module documentation](crate::error). Retry/drop/surface decisions: `is_*`
/// classifiers on this type.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The account or sync settings are unusable. Raised before any I/O.
    #[error("configuration error: {0}")]
    Config(String),

    /// Server address not usable. Raised before any I/O.
    #[error("{0}")]
    Address(String),

    /// User's own CA certificate missing or unusable. Raised before any I/O.
    #[error("{0}")]
    CustomCa(String),

    /// Mirror holds another account than server serves: its ids mean something
    /// else there. Raised before request naming one; sync starts mirror over.
    #[error("this still belongs to the previous account; refresh first")]
    AnotherAccount,

    /// No HTTP response was obtained.
    #[error("{}", transport_text(*kind, endpoint, detail))]
    Transport {
        /// The endpoint the request was for, with credentials and query removed.
        endpoint: SafeUrl,
        /// Why no response arrived.
        kind: TransportKind,
        /// Short, already-redacted detail. Never raw `reqwest::Error` display
        /// (carries URL).
        detail: String,
    },

    /// Server answered, not with success.
    ///
    /// `message` = server's `error_message` field when sent. Foreign text:
    /// plain text only, never markup (§9.3).
    #[error("server returned HTTP {status} for {endpoint}{}", .message.as_deref().map(|m| format!(": {m}")).unwrap_or_default())]
    Http {
        /// The HTTP status code.
        status: u16,
        /// The endpoint that answered, with credentials and query removed.
        endpoint: SafeUrl,
        /// The server's `error_message`, when it sent one. Foreign text.
        message: Option<String>,
    },

    /// Valid HTTP, not what API promises: wrong JSON shape, absurd field, value
    /// failing domain validation.
    #[error("malformed response from server: {0}")]
    Protocol(String),

    /// One item inside otherwise good response unusable.
    ///
    /// Caller drops item, counts it, continues. §9.2: *reject the entry rather
    /// than the sync when one item is malformed.*
    #[error("unusable {kind} (id {id:?}): {reason}")]
    Item {
        /// What sort of item it was, such as `"entry"` or `"icon"`.
        kind: &'static str,
        /// The item's server-assigned id, when known.
        id: Option<i64>,
        /// Why the item was rejected.
        reason: String,
    },

    /// The local SQLite mirror failed.
    #[error("database error: {0}")]
    Db(String),

    /// Schema migration failed. Separate from [`Error::Db`]: different
    /// recovery, and failed migration must never silently drop pending outbox
    /// (§9.4).
    #[error("database migration {version} failed: {reason}")]
    Migration {
        /// Migration that failed, or database's own version when newer than
        /// this build understands.
        version: i64,
        /// What went wrong.
        reason: String,
    },

    /// Content transform refused input: too deep, too large, or malformed past
    /// usefulness (§9.2).
    #[error("could not transform article content: {0}")]
    Content(String),

    /// The operation was cancelled, e.g. the app is shutting down.
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    /// `true` when failure concerns one item, not operation.
    ///
    /// Pull loop: drop row and continue vs abort sync.
    #[must_use]
    pub fn is_item_local(&self) -> bool {
        matches!(self, Error::Item { .. })
    }

    /// `true` when server rejects this payload forever: drop queued intent,
    /// don't retry.
    ///
    /// Narrow on purpose: **only** non-429 client error from server.
    ///
    /// Not inverse of [`Error::is_transient`]; conflating loses user data.
    /// Refused redirect or oversized body not transient (retry replays
    /// refusal), but not payload's fault either: server misconfigured or
    /// hostile. Misdirected server URL must not look like malformed request,
    /// else outbox discards user's marks and stars. Neither transient nor 4xx →
    /// stays queued until human fixes config.
    #[must_use]
    pub fn is_permanently_rejected(&self) -> bool {
        matches!(
            self,
            Error::Http { status, .. }
                if matches!(status, 400 | 411 | 413 | 414 | 415 | 422 | 431)
        )
    }

    /// `true` when retrying identical request could plausibly succeed.
    ///
    /// Outbox retry classifier. Every outbox write is absolute set (see
    /// [`crate::db::outbox`]): retry after ambiguous timeout safe, no
    /// partial-application hazard. Payoff of desired-state design.
    ///
    /// 4xx permanent *except* 429: 400 = payload malformed, resend fails
    /// identically until code changes.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Error::Transport { kind, .. } => !matches!(
                kind,
                TransportKind::RedirectRefused
                    | TransportKind::Moved
                    | TransportKind::BodyTooLarge
                    | TransportKind::Cancelled
            ),
            Error::Http { status, .. } => *status == 429 || (500..600).contains(status),
            Error::Db(_) => true,
            _ => false,
        }
    }

    /// `true` when server rejected credentials.
    ///
    /// Surface distinctly: fix = "API key revoked"; retrying never helps.
    #[must_use]
    pub fn is_auth_failure(&self) -> bool {
        matches!(
            self,
            Error::Http {
                status: 401 | 403,
                ..
            }
        )
    }

    /// What UI shows: `code|detail`. `FailureText.qml` has words for each
    /// `code`; detail = address, status, server's own words (foreign, plain
    /// text), else this error's `Display`.
    ///
    /// 401 or 403 without Miniflux's `error_message` = proxy in front refused
    /// request; key may be fine.
    #[must_use]
    pub fn reason(&self) -> String {
        let (code, detail) = match self {
            Error::Transport { kind, detail, .. } => match kind {
                TransportKind::Connect => ("connect", None),
                TransportKind::Tls => ("tls", None),
                TransportKind::Timeout => ("timeout", None),
                TransportKind::Moved => ("moved", Some(detail.clone())),
                TransportKind::RedirectRefused => ("redirect", None),
                TransportKind::BodyTooLarge => ("answer", None),
                TransportKind::Cancelled | TransportKind::Other => ("interrupted", None),
            },
            Error::Http {
                status: 401 | 403,
                message,
                ..
            } => (if message.is_some() { "key" } else { "proxy" }, None),
            Error::Http {
                message: Some(message),
                ..
            } => ("server", Some(message.clone())),
            Error::Http { status, .. } => ("status", Some(status.to_string())),
            Error::Protocol(_) | Error::Item { .. } => ("answer", None),
            Error::Db(_) | Error::Migration { .. } => ("storage", None),
            Error::Address(_) => ("address", None),
            Error::CustomCa(_) => ("certificate", None),
            Error::AnotherAccount => ("account", None),
            Error::Config(_) | Error::Content(_) | Error::Cancelled => ("other", None),
        };
        format!("{code}|{}", detail.unwrap_or_else(|| self.to_string()))
    }

    pub(crate) fn item(kind: &'static str, id: Option<i64>, reason: impl Into<String>) -> Self {
        Error::Item {
            kind,
            id,
            reason: reason.into(),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn ep() -> SafeUrl {
        SafeUrl::from(
            &Url::parse("https://user:pw@miniflux.example/v1/entries?token=SHOULD-NOT-APPEAR")
                .unwrap(),
        )
    }

    #[test]
    fn http_errors_classify_retryability() {
        let permanent = Error::Http {
            status: 400,
            endpoint: ep(),
            message: None,
        };
        let auth = Error::Http {
            status: 401,
            endpoint: ep(),
            message: None,
        };
        let throttled = Error::Http {
            status: 429,
            endpoint: ep(),
            message: None,
        };
        let server = Error::Http {
            status: 503,
            endpoint: ep(),
            message: None,
        };

        assert!(
            !permanent.is_transient(),
            "a 400 will fail identically on replay"
        );
        assert!(!auth.is_transient());
        assert!(auth.is_auth_failure());
        assert!(throttled.is_transient(), "429 is the one retryable 4xx");
        assert!(server.is_transient());
    }

    fn code(error: &Error) -> String {
        let reason = error.reason();
        reason.split_once('|').expect("a code").0.to_owned()
    }

    #[test]
    fn the_key_is_blamed_only_when_miniflux_itself_rejected_it() {
        let refused = |status, message: Option<&str>| Error::Http {
            status,
            endpoint: ep(),
            message: message.map(str::to_owned),
        };
        for status in [401, 403] {
            assert_eq!(code(&refused(status, Some("access unauthorized"))), "key");
            assert_eq!(code(&refused(status, None)), "proxy");
        }
        assert_eq!(
            refused(500, Some("database is locked")).reason(),
            "server|database is locked"
        );
        assert_eq!(refused(502, None).reason(), "status|502");
    }

    #[test]
    fn a_reason_without_an_argument_of_its_own_keeps_the_full_text() {
        let unreachable = Error::Transport {
            endpoint: ep(),
            kind: TransportKind::Connect,
            detail: "the server could not be reached".to_owned(),
        };
        assert_eq!(
            unreachable.reason(),
            "connect|could not reach the server (https://miniflux.example/v1/entries)"
        );
    }

    #[test]
    fn policy_refusals_are_not_transient() {
        for kind in [
            TransportKind::RedirectRefused,
            TransportKind::Moved,
            TransportKind::BodyTooLarge,
        ] {
            let e = Error::Transport {
                endpoint: ep(),
                kind,
                detail: String::new(),
            };
            assert!(
                !e.is_transient(),
                "{kind} is a property of the response, not the moment"
            );
        }
        let e = Error::Transport {
            endpoint: ep(),
            kind: TransportKind::Timeout,
            detail: String::new(),
        };
        assert!(e.is_transient());
    }

    #[test]
    fn item_errors_are_isolated() {
        let e = Error::item("entry", Some(7), "published_at is not a timestamp");
        assert!(e.is_item_local(), "one bad entry must not stall the sync");
        assert!(!Error::Protocol("bad envelope".into()).is_item_local());
    }

    #[test]
    fn an_errors_endpoint_can_only_be_a_safe_url() {
        let cases = [
            Error::Transport {
                endpoint: ep(),
                kind: TransportKind::Tls,
                detail: "handshake".into(),
            },
            Error::Http {
                status: 500,
                endpoint: ep(),
                message: Some("boom".into()),
            },
        ];
        for e in cases {
            let shown = e.to_string();
            let debugged = format!("{e:?}");
            for rendering in [shown, debugged] {
                assert!(!rendering.contains("pw"), "credential leaked: {rendering}");
                assert!(!rendering.contains("user:"), "userinfo leaked: {rendering}");
                assert!(
                    !rendering.contains("SHOULD-NOT-APPEAR"),
                    "query leaked: {rendering}"
                );
            }
        }
    }
}
