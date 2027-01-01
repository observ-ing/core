use std::sync::Arc;

use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use url::Url;

/// Adds security headers to all responses.
///
/// - `X-Content-Type-Options: nosniff` — prevents MIME-type sniffing
/// - `X-Frame-Options: DENY` — prevents clickjacking
/// - `Strict-Transport-Security` — enforces HTTPS (production only)
pub async fn security_headers(mut response: Response, is_production: bool) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("X-Frame-Options", HeaderValue::from_static("DENY"));
    if is_production {
        headers.insert(
            "Strict-Transport-Security",
            HeaderValue::from_static("max-age=63072000; includeSubDomains"),
        );
    }
    response
}

/// Which origins may make state-changing requests.
///
/// The session cookie is `SameSite=Lax`, so browsers don't attach it to
/// cross-site POSTs. This check is a second layer: it also covers cookies
/// issued while the cookie was `SameSite=None` and not yet replaced, browsers
/// that don't honour SameSite, and same-site but cross-origin pages. CORS
/// stops a cross-site page reading replies and blocks JSON bodies (they need
/// a preflight), but a plain form or `fetch` with a "simple" body — e.g.
/// `POST /oauth/logout`, or raw bytes to `/api/media/heic-to-jpeg` — would
/// otherwise go through. [`check_origin`] rejects those by their `Origin`.
#[derive(Debug, Clone)]
pub struct OriginPolicy {
    /// Exact origins (`scheme://host[:port]`), from `CORS_ORIGINS` and
    /// `PUBLIC_URL`.
    allowed: Vec<String>,
    /// `CORS_ORIGINS=*`: every origin is already trusted.
    allow_any: bool,
    /// Local dev: also trust any `localhost` / `127.0.0.1` origin, since the
    /// Vite dev server and process-compose ports vary.
    allow_loopback: bool,
}

impl OriginPolicy {
    pub fn new(cors_origins: &[String], public_url: Option<&str>) -> Self {
        let allowed = cors_origins
            .iter()
            .map(String::as_str)
            .chain(public_url)
            .filter_map(origin_of)
            .collect();
        Self {
            allowed,
            allow_any: cors_origins.iter().any(|o| o == "*"),
            allow_loopback: public_url.is_none(),
        }
    }

    /// Whether a request with these headers may change state.
    ///
    /// Requests with no `Origin` and no `Sec-Fetch-Site: cross-site` come
    /// from non-browser clients (the native app, Cloud Tasks, curl), which
    /// can't carry a victim's cookie, so they pass.
    fn allows(&self, headers: &HeaderMap) -> bool {
        let Some(origin) = headers.get(header::ORIGIN) else {
            return headers
                .get("sec-fetch-site")
                .is_none_or(|v| v.as_bytes() != b"cross-site");
        };
        if self.allow_any {
            return true;
        }
        // `Origin: null` (sandboxed frames, some redirects) never matches.
        let Some(origin) = origin.to_str().ok().and_then(origin_of) else {
            return false;
        };
        self.allowed.contains(&origin) || (self.allow_loopback && is_loopback_origin(&origin))
    }
}

/// `scheme://host[:port]` of a URL or origin, normalized (lowercase host,
/// default port dropped), or `None` if it has no host. Built by hand rather
/// than with `Url::origin`, which turns non-web schemes like `app://`
/// into an opaque `null` that would match every other such scheme.
fn origin_of(url: &str) -> Option<String> {
    let url = Url::parse(url.trim()).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

fn is_loopback_origin(origin: &str) -> bool {
    Url::parse(origin)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h == "localhost" || h == "127.0.0.1" || h == "[::1]")
        })
        .unwrap_or(false)
}

/// CSRF defence: rejects state-changing requests (anything but GET, HEAD and
/// OPTIONS) whose `Origin` isn't allowed by [`OriginPolicy`].
pub async fn check_origin(policy: Arc<OriginPolicy>, req: Request, next: Next) -> Response {
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && !policy.allows(req.headers()) {
        tracing::warn!(
            method = %req.method(),
            path = %req.uri().path(),
            origin = ?req.headers().get(header::ORIGIN),
            "Rejecting cross-origin request"
        );
        return (StatusCode::FORBIDDEN, "Cross-origin request rejected").into_response();
    }
    next.run(req).await
}

/// Content-Security-Policy for the frontend's HTML pages. Browsers also
/// report what it blocks to `/api/csp-report` (see
/// [`crate::routes::csp_report`]), so a resource it breaks shows up in logs.
///
/// - Scripts are only the built bundle (Vite emits no inline scripts).
/// - Styles allow inline: Emotion (MUI) injects `<style>` tags and MapLibre
///   sets `style` attributes.
/// - Images come from any https host: taxon photos (GBIF, iNaturalist,
///   Wikimedia, ...) and avatars arrive as URLs from many sources.
/// - `connect-src` lists the APIs the frontend calls directly: the map tile
///   and style hosts, Nominatim place search, and Wikidata/Wikimedia Commons.
///   `blob:` is for visual ID, which fetches the picked photo's preview URL.
/// - MapLibre runs its worker from a bundle file and spawns from `blob:`.
///
/// Production adds [`UPGRADE_INSECURE_REQUESTS`].
pub const FRONTEND_CSP: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self'; ",
    "style-src 'self' 'unsafe-inline'; ",
    "img-src 'self' data: blob: https:; ",
    "font-src 'self' data:; ",
    "connect-src 'self' blob: https://api.maptiler.com https://*.cartocdn.com ",
    "https://nominatim.openstreetmap.org https://query.wikidata.org ",
    "https://commons.wikimedia.org; ",
    "worker-src 'self' blob:; ",
    "manifest-src 'self'; ",
    "object-src 'none'; ",
    "base-uri 'self'; ",
    "form-action 'self'; ",
    "frame-ancestors 'none'; ",
    "report-uri /api/csp-report; ",
    "report-to csp",
);

/// Turns stray `http://` URLs (e.g. a taxon photo from GBIF media) into
/// `https://` before the checks in [`FRONTEND_CSP`], rather than blocking
/// them. Production only: it upgrades same-origin requests too, which would
/// break the built frontend opened over plain http on a LAN address.
const UPGRADE_INSECURE_REQUESTS: &str = "upgrade-insecure-requests; ";

/// The `Content-Security-Policy` value [`frontend_csp`] sends.
pub fn frontend_csp_value(is_production: bool) -> HeaderValue {
    let policy = if is_production {
        format!("{UPGRADE_INSECURE_REQUESTS}{FRONTEND_CSP}")
    } else {
        FRONTEND_CSP.to_string()
    };
    HeaderValue::from_str(&policy).expect("static CSP is a valid header value")
}

/// Adds the frontend CSP (`policy`, from [`frontend_csp_value`]) to HTML
/// responses from the static frontend. Only documents need it; scripts
/// (including MapLibre's worker) are left alone.
pub async fn frontend_csp(policy: HeaderValue, mut response: Response) -> Response {
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"));
    if is_html {
        let headers = response.headers_mut();
        headers.insert("Content-Security-Policy", policy);
        headers.insert(
            "Reporting-Endpoints",
            HeaderValue::from_static("csp=\"/api/csp-report\""),
        );
    }
    response
}

/// Per-path `Cache-Control` for the static frontend.
///
/// Without this, browsers fall back to heuristic freshness on `index.html`
/// and `sw.js` — meaning a deploy can take two reloads to surface (the
/// first reload pulls a stale `index.html` from HTTP cache, which still
/// references the previous asset hash; only the second reload picks up
/// the new bundle). `no-cache` forces a conditional GET so revisiting
/// users always revalidate the entry points.
///
/// Hashed assets under `/assets/` and Workbox runtime files are content-
/// addressed, so they get a long-lived `immutable` directive.
pub async fn static_cache_control(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let mut response = next.run(req).await;

    let value: Option<&'static str> = match path.as_str() {
        "/" | "/index.html" | "/sw.js" | "/registerSW.js" | "/manifest.webmanifest" => {
            Some("no-cache")
        }
        p if p.starts_with("/assets/") || p.starts_with("/workbox-") => {
            Some("public, max-age=31536000, immutable")
        }
        _ => None,
    };

    if let Some(value) = value {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frontend_csp_goes_on_html_only() {
        let respond = |content_type: &'static str| {
            let mut resp = Response::new(axum::body::Body::empty());
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            frontend_csp(frontend_csp_value(false), resp)
        };
        let html = respond("text/html; charset=utf-8").await;
        assert_eq!(html.headers()["Content-Security-Policy"], FRONTEND_CSP);
        assert_eq!(
            html.headers()["Reporting-Endpoints"],
            "csp=\"/api/csp-report\""
        );
        let js = respond("text/javascript").await;
        assert!(!js.headers().contains_key("Content-Security-Policy"));
    }

    /// Visual ID on upload reads the picked photo by fetching its `blob:`
    /// preview URL, which `'self'` doesn't cover.
    #[test]
    fn frontend_csp_lets_the_page_fetch_blob_urls() {
        let connect_src = FRONTEND_CSP
            .split("; ")
            .find(|d| d.starts_with("connect-src "))
            .unwrap();
        assert!(connect_src.split(' ').any(|source| source == "blob:"));
    }

    #[test]
    fn only_production_upgrades_insecure_requests() {
        let prod = frontend_csp_value(true);
        assert!(prod
            .to_str()
            .unwrap()
            .starts_with("upgrade-insecure-requests; "));
        assert!(!frontend_csp_value(false)
            .to_str()
            .unwrap()
            .contains("upgrade-insecure-requests"));
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        map
    }

    fn production() -> OriginPolicy {
        OriginPolicy::new(
            &[
                "https://observ.ing".to_string(),
                "https://exact.observ.ing".to_string(),
            ],
            Some("https://observ.ing/"),
        )
    }

    #[test]
    fn allowed_origins_pass() {
        let policy = production();
        for origin in [
            "https://observ.ing",
            "https://OBSERV.ing:443",
            "https://exact.observ.ing",
        ] {
            assert!(policy.allows(&headers(&[("origin", origin)])), "{origin}");
        }
    }

    #[test]
    fn other_origins_are_rejected() {
        let policy = production();
        for origin in [
            "https://evil.example",
            "http://observ.ing",
            "https://observ.ing.evil.example",
            "http://localhost:5173",
            "evil://localhost",
            "null",
            "",
        ] {
            assert!(!policy.allows(&headers(&[("origin", origin)])), "{origin}");
        }
    }

    #[test]
    fn requests_without_origin_pass_unless_marked_cross_site() {
        let policy = production();
        assert!(policy.allows(&headers(&[])));
        assert!(policy.allows(&headers(&[("sec-fetch-site", "same-origin")])));
        assert!(policy.allows(&headers(&[("sec-fetch-site", "none")])));
        assert!(!policy.allows(&headers(&[("sec-fetch-site", "cross-site")])));
    }

    #[test]
    fn dev_trusts_any_loopback_origin() {
        let policy = OriginPolicy::new(&["http://localhost:3000".to_string()], None);
        assert!(policy.allows(&headers(&[("origin", "http://127.0.0.1:5173")])));
        assert!(policy.allows(&headers(&[("origin", "http://localhost:4173")])));
        assert!(!policy.allows(&headers(&[("origin", "https://evil.example")])));
    }

    #[test]
    fn wildcard_cors_trusts_every_origin() {
        let policy = OriginPolicy::new(&["*".to_string()], Some("https://observ.ing"));
        assert!(policy.allows(&headers(&[("origin", "https://anything.example")])));
    }

    #[tokio::test]
    async fn middleware_rejects_cross_origin_posts_only() {
        use axum::routing::post;
        use tower::ServiceExt;

        let policy = Arc::new(production());
        let app = axum::Router::new()
            .route("/x", post(|| async { "ok" }).get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(move |req, next| {
                check_origin(policy.clone(), req, next)
            }));
        let send = |method: Method, origin: &str| {
            let app = app.clone();
            let req = Request::builder()
                .method(method)
                .uri("/x")
                .header(header::ORIGIN, origin)
                .body(axum::body::Body::empty())
                .unwrap();
            async move { app.oneshot(req).await.unwrap().status() }
        };

        assert_eq!(
            send(Method::POST, "https://evil.example").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(Method::DELETE, "https://evil.example").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(Method::GET, "https://evil.example").await,
            StatusCode::OK
        );
        assert_eq!(
            send(Method::POST, "https://observ.ing").await,
            StatusCode::OK
        );
    }
}
