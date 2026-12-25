//! Failed secure connection = [`TransportKind::Tls`], not "could not reach the
//! server": reader checks certificate or address, not network.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::Arc;

use base64::Engine as _;
use rustls::pki_types::PrivatePkcs8KeyDer;
use url::Url;
use vuo_core::api::{Transport, TransportConfig};
use vuo_core::error::TransportKind;
use vuo_core::redact::ApiToken;
use vuo_core::Error;

fn https_url(listener: &TcpListener) -> Url {
    let port = listener.local_addr().expect("address").port();
    Url::parse(&format!("https://127.0.0.1:{port}/")).expect("url")
}

const EC_WITH_SHA256: &[u8] = &[
    0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2,
];
const COMMON_NAME: &[u8] = &[0x06, 3, 0x55, 4, 3];
const BASIC_CONSTRAINTS: &[u8] = &[0x06, 3, 0x55, 0x1d, 0x13];
const SUBJECT_ALT_NAME: &[u8] = &[0x06, 3, 0x55, 0x1d, 0x11];

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let length = u16::try_from(content.len()).expect("a short value");
    let mut out = vec![tag, 0x82];
    out.extend(length.to_be_bytes());
    if length < 128 {
        out = vec![tag, length.to_be_bytes()[1]];
    } else if length < 256 {
        out = vec![tag, 0x81, length.to_be_bytes()[1]];
    }
    out.extend(content);
    out
}

fn name(common_name: &str) -> Vec<u8> {
    let value = der(0x0c, &[common_name.as_bytes()]);
    let attribute = der(0x30, &[COMMON_NAME, &value]);
    der(0x30, &[&der(0x31, &[&attribute])])
}

struct Key {
    pkcs8: Vec<u8>,
    signing: Arc<dyn rustls::sign::SigningKey>,
}

impl Key {
    fn generate() -> Self {
        let pkcs8 = ring::signature::EcdsaKeyPair::generate_pkcs8(
            &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &ring::rand::SystemRandom::new(),
        )
        .expect("key")
        .as_ref()
        .to_vec();
        let der = PrivatePkcs8KeyDer::from(pkcs8.clone()).into();
        let signing = rustls::crypto::ring::sign::any_ecdsa_type(&der).expect("signing key");
        Key { pkcs8, signing }
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.signing
            .choose_scheme(&[rustls::SignatureScheme::ECDSA_NISTP256_SHA256])
            .expect("scheme")
            .sign(message)
            .expect("signature")
    }
}

struct Certificate<'a> {
    subject: &'a str,
    key: &'a Key,
    issuer: &'a str,
    issuer_key: &'a Key,
    last_year: &'a str,
    extension: Vec<u8>,
}

impl Certificate<'_> {
    fn der(&self) -> Vec<u8> {
        let until = format!("{}0101000000Z", self.last_year);
        let validity = der(
            0x30,
            &[
                &der(0x18, &[b"20000101000000Z"]),
                &der(0x18, &[until.as_bytes()]),
            ],
        );
        let public_key = self.key.signing.public_key().expect("public key");
        let body = der(
            0x30,
            &[
                &der(0xa0, &[&[2, 1, 2]]),
                &[2, 1, 1],
                EC_WITH_SHA256,
                &name(self.issuer),
                &validity,
                &name(self.subject),
                &public_key,
                &der(0xa3, &[&der(0x30, &[&self.extension])]),
            ],
        );
        let signature = der(3, &[&[0], &self.issuer_key.sign(&body)]);
        der(0x30, &[&body, EC_WITH_SHA256, &signature])
    }
}

fn valid_for_localhost() -> Vec<u8> {
    let names = der(0x30, &[&der(0x87, &[&[127, 0, 0, 1]])]);
    der(0x30, &[SUBJECT_ALT_NAME, &der(4, &[&names])])
}

fn ca_pem(key: &Key) -> Vec<u8> {
    let is_ca = der(0x30, &[&[1, 1, 0xff]]);
    let certificate = Certificate {
        subject: "ca",
        key,
        issuer: "ca",
        issuer_key: key,
        last_year: "2999",
        extension: der(0x30, &[BASIC_CONSTRAINTS, &der(4, &[&is_ca])]),
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(certificate.der());
    format!("-----BEGIN CERTIFICATE-----\n{encoded}\n-----END CERTIFICATE-----\n").into_bytes()
}

fn server_with(certificate: &Certificate<'_>) -> Url {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().into()],
            PrivatePkcs8KeyDer::from(certificate.key.pkcs8.clone()).into(),
        )
        .expect("server config");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = https_url(&listener);
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut tls = rustls::ServerConnection::new(Arc::new(config)).expect("tls");
        let mut tls = rustls::Stream::new(&mut tls, &mut stream);
        let mut request = [0; 4096];
        if tls.read(&mut request).is_ok() {
            let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
    });
    url
}

fn signed_by_ca<'a>(ca: &'a Key, key: &'a Key, last_year: &'a str) -> Certificate<'a> {
    Certificate {
        subject: "server",
        key,
        issuer: "ca",
        issuer_key: ca,
        last_year,
        extension: valid_for_localhost(),
    }
}

async fn get(origin: &Url, extra_ca_pem: Option<Vec<u8>>) -> vuo_core::Result<Vec<u8>> {
    let config = TransportConfig {
        extra_ca_pem,
        ..TransportConfig::default()
    };
    Transport::new(origin.clone(), ApiToken::new("t"), &config)?
        .send(reqwest::Method::GET, origin.clone(), None)
        .await
        .map(|response| response.body)
}

fn kind_of(result: vuo_core::Result<Vec<u8>>) -> TransportKind {
    match result {
        Err(Error::Transport { kind, .. }) => kind,
        other => panic!("expected a transport error, got {other:?}"),
    }
}

#[tokio::test]
async fn a_self_signed_certificate_is_not_reported_as_an_unreachable_server() {
    let key = Key::generate();
    let origin = server_with(&Certificate {
        subject: "server",
        key: &key,
        issuer: "server",
        issuer_key: &key,
        last_year: "2999",
        extension: valid_for_localhost(),
    });
    let error = get(&origin, None).await.expect_err("nobody vouches for it");
    assert!(
        error.to_string().contains("CA certificate"),
        "the way out is not named: {error}"
    );
    assert_eq!(kind_of(Err(error)), TransportKind::Tls);
}

#[tokio::test]
async fn an_expired_certificate_from_the_supplied_ca_is_not_reported_as_an_unreachable_server() {
    let (ca, key) = (Key::generate(), Key::generate());
    let origin = server_with(&signed_by_ca(&ca, &key, "2001"));
    let result = get(&origin, Some(ca_pem(&ca))).await;
    assert_eq!(kind_of(result), TransportKind::Tls);
}

#[tokio::test]
async fn a_valid_certificate_from_the_supplied_ca_is_accepted() {
    let (ca, key) = (Key::generate(), Key::generate());
    let origin = server_with(&signed_by_ca(&ca, &key, "2999"));
    let body = get(&origin, Some(ca_pem(&ca)))
        .await
        .expect("the supplied CA vouches for this server");
    assert_eq!(body, b"ok");
}

#[tokio::test]
async fn a_server_without_https_is_not_reported_as_an_unreachable_server() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = https_url(&listener);
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut hello = [0; 4096];
        let _ = stream.read(&mut hello);
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
    });
    assert_eq!(kind_of(get(&origin, None).await), TransportKind::Tls);
}

#[tokio::test]
async fn a_closed_port_is_still_reported_as_an_unreachable_server() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = https_url(&listener);
    drop(listener);
    assert_eq!(kind_of(get(&origin, None).await), TransportKind::Connect);
}
