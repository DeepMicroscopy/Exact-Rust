//! Password sign-in under attack: who is asking (`client_ip`), how often a client may fail (`LoginGuard`), and password hashing that does
//! not stand in the way of the rest of the server (`verify`).
//!
//! A password check is 600,000 rounds of PBKDF2: tens of milliseconds of CPU. Run on the async worker threads, a few parallel sign-ins
//! (right or wrong) would stop every other request. `verify` runs the hash on blocking threads, and at most as many at a time as there
//! are cores. `LoginGuard` refuses a client that failed too often lately (`EXACT_LOGIN_MAX_FAILURES` in `EXACT_LOGIN_WINDOW_SECONDS`,
//! default 20 in 600) before any hash is computed. A client is its address: the peer of the connection, or, behind the reverse proxy
//! (a peer on a loopback or private address, or `EXACT_TRUST_PROXY=1`), the last entry of `X-Forwarded-For` (the one the proxy appended).
//! Without that, everybody behind the proxy would be one client and 20 failures anywhere would lock everybody out.

use axum::{
    extract::{ConnectInfo, Request},
    http::{HeaderMap, HeaderValue},
    middleware::Next,
    response::Response,
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Loopback, private (RFC 1918, unique local) or link-local: where a reverse proxy on the same host or in the same network connects from.
fn is_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        std::net::IpAddr::V6(v) => {
            v.is_loopback()
                || (v.segments()[0] & 0xfe00) == 0xfc00
                || (v.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub const CLIENT_HEADER: &str = "x-exact-client-ip";

fn trust_proxy() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| std::env::var("EXACT_TRUST_PROXY").is_ok_and(|v| v == "1" || v == "true"))
}

/// Puts the address of the client in the `x-exact-client-ip` header (whatever the client sent under that name is dropped).
pub async fn client_ip(mut req: Request, next: Next) -> Response {
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    let peer = peer_ip.map(|ip| ip.to_string());
    let behind_proxy = trust_proxy() || peer_ip.is_some_and(is_local);
    let forwarded = behind_proxy
        .then(|| {
            req.headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
        .flatten();
    req.headers_mut().remove(CLIENT_HEADER);
    if let Some(ip) = forwarded.or(peer) {
        if let Ok(v) = HeaderValue::from_str(&ip) {
            req.headers_mut().insert(CLIENT_HEADER, v);
        }
    }
    next.run(req).await
}

pub fn client_of(headers: &HeaderMap) -> String {
    headers
        .get(CLIENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .to_string()
}

#[derive(Clone)]
pub struct LoginGuard {
    failures: Arc<Mutex<HashMap<String, (u32, Instant)>>>,
    max: u32,
    window: Duration,
}

impl Default for LoginGuard {
    fn default() -> Self {
        let get = |k: &str, d: u64| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(d)
        };
        Self::new(
            get("EXACT_LOGIN_MAX_FAILURES", 20) as u32,
            Duration::from_secs(get("EXACT_LOGIN_WINDOW_SECONDS", 600)),
        )
    }
}

impl LoginGuard {
    pub fn new(max: u32, window: Duration) -> Self {
        Self {
            failures: Default::default(),
            max,
            window,
        }
    }

    /// `Err(seconds to wait)` when this client has failed too often within the window.
    pub fn check(&self, client: &str) -> Result<(), u64> {
        let map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(client) {
            Some((n, since)) if *n >= self.max && since.elapsed() < self.window => {
                Err((self.window - since.elapsed()).as_secs() + 1)
            }
            _ => Ok(()),
        }
    }

    pub fn failed(&self, client: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 10_000 {
            let w = self.window;
            map.retain(|_, (_, since)| since.elapsed() < w);
        }
        let e = map.entry(client.to_string()).or_insert((0, Instant::now()));
        if e.1.elapsed() >= self.window {
            *e = (0, Instant::now());
        }
        e.0 += 1;
    }

    pub fn succeeded(&self, client: &str) {
        self.failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(client);
    }
}

fn permits() -> &'static tokio::sync::Semaphore {
    static S: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    S.get_or_init(|| {
        tokio::sync::Semaphore::new(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2),
        )
    })
}

/// `verify_password` on a blocking thread, a few at a time.
pub async fn verify(password: &str, encoded: &str) -> bool {
    let Ok(_permit) = permits().acquire().await else {
        return false;
    };
    let (p, e) = (password.to_string(), encoded.to_string());
    tokio::task::spawn_blocking(move || exact_auth::hashers::verify_password(&p, &e))
        .await
        .unwrap_or(false)
}

/// A credential id that looks like a real one and is the same every time for the same name (until the server restarts): what
/// `passkey/begin` offers for a name without passkeys, so that the answer does not tell whether the name exists.
pub fn decoy_credential_id(name: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use sha2::{Digest, Sha256};
    static SECRET: OnceLock<String> = OnceLock::new();
    let secret = SECRET.get_or_init(|| exact_auth::tokens::random_token(32));
    let d = Sha256::digest(format!("{secret}\0{name}").as_bytes());
    URL_SAFE_NO_PAD.encode(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_fails_too_often_waits_until_the_window_is_over() {
        let g = LoginGuard::new(3, Duration::from_secs(600));
        assert!(g.check("1.2.3.4").is_ok());
        for _ in 0..3 {
            g.failed("1.2.3.4");
        }
        assert!(g.check("1.2.3.4").is_err());
        assert!(g.check("5.6.7.8").is_ok(), "other clients are not affected");
        g.succeeded("1.2.3.4");
        assert!(g.check("1.2.3.4").is_ok());
        let short = LoginGuard::new(1, Duration::from_millis(1));
        short.failed("x");
        std::thread::sleep(Duration::from_millis(5));
        assert!(short.check("x").is_ok());
    }

    #[test]
    fn proxies_are_found_on_local_addresses() {
        assert!(is_local("127.0.0.1".parse().unwrap()));
        assert!(is_local("172.18.0.2".parse().unwrap()));
        assert!(is_local("10.1.2.3".parse().unwrap()));
        assert!(is_local("::1".parse().unwrap()));
        assert!(is_local("fd00::1".parse().unwrap()));
        assert!(!is_local("134.1.2.3".parse().unwrap()));
        assert!(!is_local("2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn the_decoy_is_stable_and_differs_between_names() {
        assert_eq!(decoy_credential_id("a"), decoy_credential_id("a"));
        assert_ne!(decoy_credential_id("a"), decoy_credential_id("b"));
    }
}
