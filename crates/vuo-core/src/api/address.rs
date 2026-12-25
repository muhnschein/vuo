//! Server address as the user types it.

use url::Url;

use crate::error::{Error, Result};

/// Address the user typed → base URL of the Miniflux server.
///
/// No scheme → `https`: key never leaves in clear unless user typed `http://`.
/// Trailing `/v1` goes: Miniflux shows it as "API Endpoint" beside key;
/// [`MinifluxClient`](super::MinifluxClient) adds it itself.
///
/// # Errors
///
/// [`Error::Address`] when not an `http`/`https` address with a host.
pub fn server_address(typed: &str) -> Result<Url> {
    let typed = typed.trim();
    let parsed = if typed.contains("://") {
        Url::parse(typed)
    } else {
        Url::parse(&format!("https://{typed}"))
    };
    let mut url = parsed
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or_else(|| {
            Error::Address(
                "the server address is not a web address like https://miniflux.example.com/"
                    .to_owned(),
            )
        })?;
    if let Some(base) = url.path().trim_end_matches('/').strip_suffix("/v1") {
        let base = format!("{base}/");
        url.set_path(&base);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_scheme_means_https() {
        for (typed, meant) in [
            ("miniflux.example.com", "https://miniflux.example.com/"),
            (" nas.local:8080 ", "https://nas.local:8080/"),
            ("10.77.0.1:8083/reader", "https://10.77.0.1:8083/reader"),
            ("[fd00::1]:8080", "https://[fd00::1]:8080/"),
        ] {
            let url = server_address(typed).expect(typed);
            assert_eq!(url.as_str(), meant, "{typed}");
        }
    }

    #[test]
    fn a_typed_scheme_stays() {
        for (typed, meant) in [
            ("http://nas.local:8080", "http://nas.local:8080/"),
            ("HTTPS://h.example/reader/", "https://h.example/reader/"),
        ] {
            let url = server_address(typed).expect(typed);
            assert_eq!(url.as_str(), meant, "{typed}");
        }
    }

    #[test]
    fn the_api_endpoint_miniflux_shows_beside_the_key_means_its_server() {
        for (typed, meant) in [
            ("https://h.example/v1/", "https://h.example/"),
            ("https://h.example/v1", "https://h.example/"),
            ("https://h.example/reader/v1/", "https://h.example/reader/"),
            ("https://h.example/dev1", "https://h.example/dev1"),
        ] {
            let url = server_address(typed).expect(typed);
            assert_eq!(url.as_str(), meant, "{typed}");
        }
    }

    #[test]
    fn an_address_no_miniflux_can_have_is_refused() {
        for typed in ["", "https://", "ftp://h.example/", "my server", "file:///x"] {
            assert!(
                matches!(server_address(typed), Err(Error::Address(_))),
                "{typed:?} was accepted"
            );
        }
    }
}
