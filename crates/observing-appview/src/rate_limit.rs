//! Per-client-IP rate limits for routes that make the appview fetch from
//! other servers on an anonymous caller's behalf (`/oauth/login` resolves any
//! handle; `/media/*` fetches from any DID's PDS).
//!
//! Limits are per instance and in memory: with a few Cloud Run instances an
//! abuser gets a few times the limit, which still bounds them.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use moka::future::Cache;

/// Most clients tracked at once; beyond this the least recently seen are
/// dropped (and start again with a full bucket).
const MAX_CLIENTS: u64 = 100_000;

/// A token bucket per client: `burst` requests at once, refilling at
/// `per_second`.
pub struct IpRateLimiter {
    name: &'static str,
    burst: f64,
    per_second: f64,
    buckets: Cache<IpAddr, Arc<Mutex<Bucket>>>,
}

struct Bucket {
    tokens: f64,
    updated: Instant,
}

impl IpRateLimiter {
    pub fn new(name: &'static str, burst: u32, per_second: f64) -> Self {
        let burst = f64::from(burst);
        // Once a bucket would have refilled, forgetting it changes nothing.
        let refill = Duration::from_secs_f64(burst / per_second);
        Self {
            name,
            burst,
            per_second,
            buckets: Cache::builder()
                .max_capacity(MAX_CLIENTS)
                .time_to_idle(refill)
                .build(),
        }
    }

    /// Take a token for `client`, or say how long until one is available.
    async fn check(&self, client: IpAddr, now: Instant) -> Result<(), Duration> {
        let bucket = self
            .buckets
            .get_with(client, async {
                Arc::new(Mutex::new(Bucket {
                    tokens: self.burst,
                    updated: now,
                }))
            })
            .await;
        let mut bucket = bucket.lock().unwrap_or_else(|e| e.into_inner());
        let elapsed = now.saturating_duration_since(bucket.updated).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.per_second).min(self.burst);
        bucket.updated = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f64(
                (1.0 - bucket.tokens) / self.per_second,
            ))
        }
    }
}

/// Middleware: answer 429 with `Retry-After` once the caller's IP is over
/// `limiter`'s rate.
pub async fn limit(limiter: Arc<IpRateLimiter>, req: Request, next: Next) -> Response {
    let client = client_key(req.headers());
    match limiter.check(client, Instant::now()).await {
        Ok(()) => next.run(req).await,
        Err(retry_after) => {
            tracing::warn!(
                limiter = limiter.name,
                client = %client,
                path = %req.uri().path(),
                "Rate limited"
            );
            // Rounded up: a client that waits exactly this long gets a token.
            let secs = (retry_after.as_secs_f64().ceil() as u64).max(1);
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from(secs))],
                "Too many requests",
            )
                .into_response()
        }
    }
}

/// The key a request is limited by: the client's IP, with IPv6 cut to its
/// /64 (one subscriber's allocation, so rotating addresses within it
/// doesn't escape the limit).
///
/// The IP is the last `X-Forwarded-For` entry: Cloud Run's front end appends
/// the address it saw, after anything the client sent itself. With no header
/// (local dev, no proxy) every request shares one key.
fn client_key(headers: &HeaderMap) -> IpAddr {
    let ip = headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|ip| ip.trim().parse::<IpAddr>().ok())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[tokio::test]
    async fn allows_a_burst_then_refills() {
        let limiter = IpRateLimiter::new("test", 3, 1.0);
        let start = Instant::now();
        let client = ip("203.0.113.7");
        for _ in 0..3 {
            assert!(limiter.check(client, start).await.is_ok());
        }
        let wait = limiter.check(client, start).await.unwrap_err();
        assert_eq!(wait, Duration::from_secs(1));

        // Other clients have their own bucket.
        assert!(limiter.check(ip("203.0.113.8"), start).await.is_ok());

        // One token back after a second; still only one.
        let later = start + Duration::from_secs(1);
        assert!(limiter.check(client, later).await.is_ok());
        assert!(limiter.check(client, later).await.is_err());
    }

    #[test]
    fn client_key_uses_the_last_forwarded_address() {
        let headers = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", HeaderValue::from_str(v).unwrap());
            h
        };
        // A client-supplied entry before the front end's is ignored.
        assert_eq!(
            client_key(&headers("1.2.3.4, 198.51.100.9")),
            ip("198.51.100.9")
        );
        assert_eq!(client_key(&headers("198.51.100.9")), ip("198.51.100.9"));
        assert_eq!(client_key(&HeaderMap::new()), ip("0.0.0.0"));
        assert_eq!(client_key(&headers("garbage")), ip("0.0.0.0"));
    }

    #[test]
    fn client_key_groups_ipv6_by_64() {
        let headers = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", HeaderValue::from_str(v).unwrap());
            h
        };
        assert_eq!(
            client_key(&headers("2001:db8:1:2:aaaa::1")),
            client_key(&headers("2001:db8:1:2:bbbb::2"))
        );
        assert_ne!(
            client_key(&headers("2001:db8:1:2::1")),
            client_key(&headers("2001:db8:1:3::1"))
        );
        assert_eq!(
            client_key(&headers("::ffff:198.51.100.9")),
            ip("198.51.100.9")
        );
    }

    #[tokio::test]
    async fn middleware_answers_429_with_retry_after() {
        use axum::routing::get;
        use tower::ServiceExt;

        let limiter = Arc::new(IpRateLimiter::new("test", 1, 0.5));
        let app = axum::Router::new()
            .route("/x", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(move |req, next| {
                limit(limiter.clone(), req, next)
            }));
        let send = || {
            let req = Request::builder()
                .uri("/x")
                .header("x-forwarded-for", "198.51.100.9")
                .body(axum::body::Body::empty())
                .unwrap();
            app.clone().oneshot(req)
        };
        assert_eq!(send().await.unwrap().status(), StatusCode::OK);
        let limited = send().await.unwrap();
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()[header::RETRY_AFTER], "2");
    }
}
