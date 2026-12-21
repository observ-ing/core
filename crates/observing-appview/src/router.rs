//! The appview's HTTP API: every route, with the layers around them. The
//! static frontend (or the Vite proxy) is added on top of this in `main`.

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::{header, HeaderName, Method};
use axum::middleware as axum_middleware;
use axum::routing::{get, post};
use axum::Router;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tracing::info;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::state::AppState;
use crate::{middleware, openapi, rate_limit, routes};

/// The API router. `cors_origins` is `CORS_ORIGINS`; `task_routes` mounts
/// the `/tasks/*` routes Cloud Tasks calls (see [`routes::tasks`]).
pub fn api(state: AppState, cors_origins: &[String], task_routes: bool) -> Router {
    // CORS
    let cors = if cors_origins.iter().any(|o| o == "*") {
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any)
            .expose_headers([HeaderName::from_static(routes::taxonomy::HAS_MORE_HEADER)])
    } else {
        let origins: Vec<_> = cors_origins.iter().filter_map(|o| o.parse().ok()).collect();
        CorsLayer::new()
            .allow_origin(origins)
            .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
            .allow_headers([header::CONTENT_TYPE, header::COOKIE, header::AUTHORIZATION])
            .allow_credentials(true)
            .expose_headers([HeaderName::from_static(routes::taxonomy::HAS_MORE_HEADER)])
    };

    // Routes that fetch from other servers for anonymous callers. Login is a
    // person typing a handle; media is a page of images, but only cache
    // misses do outbound work, so its limit is generous. Production only:
    // locally there's no X-Forwarded-For, so every request (including a
    // whole e2e run) would share one bucket.
    let rate_limits_on = state.public_url.is_some();
    let limited = |limiter: rate_limit::IpRateLimiter| {
        let limiter = Arc::new(limiter);
        axum_middleware::from_fn(move |req, next: axum_middleware::Next| {
            let limiter = limiter.clone();
            async move {
                if rate_limits_on {
                    rate_limit::limit(limiter, req, next).await
                } else {
                    next.run(req).await
                }
            }
        })
    };
    let login_limit = limited(rate_limit::IpRateLimiter::new("oauth_login", 10, 1.0 / 6.0));
    let media_limit = limited(rate_limit::IpRateLimiter::new("media", 300, 10.0));

    Router::new()
        // Health
        .route("/health", get(routes::health::health))
        // OAuth
        .route(
            "/oauth/client-metadata.json",
            get(routes::oauth::client_metadata),
        )
        .route(
            "/oauth/login",
            get(routes::oauth::login).layer(login_limit.clone()),
        )
        .route(
            "/oauth/app/login",
            get(routes::oauth::app_login).layer(login_limit),
        )
        .route("/oauth/app/token", post(routes::oauth::app_token))
        .route("/oauth/callback", get(routes::oauth::callback))
        .route("/oauth/logout", post(routes::oauth::logout))
        .route("/oauth/me", get(routes::oauth::me))
        // Occurrences - specific routes before wildcard
        .route(
            "/api/occurrences/nearby",
            get(routes::occurrences::get_nearby),
        )
        .route("/api/occurrences/feed", get(routes::occurrences::get_feed))
        .route("/api/occurrences/bbox", get(routes::occurrences::get_bbox))
        .route(
            "/api/occurrences/geojson",
            get(routes::occurrences::get_geojson),
        )
        .route(
            "/api/occurrences/{*uri}",
            get(routes::occurrences::get_occurrence).delete(routes::occurrences::delete_occurrence),
        )
        // Occurrences write (no wildcard)
        .route(
            "/api/occurrences",
            post(routes::occurrences::create_occurrence)
                .put(routes::occurrences::update_occurrence),
        )
        // Feeds
        .route("/api/feeds/explore", get(routes::feeds::get_explore))
        .route("/api/feeds/home", get(routes::feeds::get_home))
        // Profiles
        .route(
            "/api/profiles/{did}/feed",
            get(routes::profiles::get_profile_feed),
        )
        // Identifications
        .route(
            "/api/identifications",
            post(routes::identifications::create_identification),
        )
        .route(
            "/api/identifications/{*uri}",
            get(routes::identifications::get_for_occurrence)
                .delete(routes::identifications::delete_identification),
        )
        // Comments
        .route("/api/comments", post(routes::comments::create_comment))
        // Likes
        .route(
            "/api/likes",
            post(routes::likes::create_like).delete(routes::likes::delete_like),
        )
        // Interactions
        .route(
            "/api/interactions",
            post(routes::interactions::create_interaction),
        )
        .route(
            "/api/interactions/occurrence/{*uri}",
            get(routes::interactions::get_for_occurrence),
        )
        // Notifications
        .route("/api/notifications", get(routes::notifications::list))
        .route(
            "/api/notifications/unread-count",
            get(routes::notifications::unread_count),
        )
        .route(
            "/api/notifications/read",
            post(routes::notifications::mark_read),
        )
        // User preferences
        .route(
            "/api/user/preferences",
            get(routes::preferences::get_preferences).put(routes::preferences::update_preferences),
        )
        .route(
            "/api/user/upload-limit",
            get(routes::upload_limit::get_upload_limit),
        )
        // iNaturalist cross-posting
        .route("/api/inat/authorize", get(routes::inat::authorize))
        .route("/api/inat/callback", get(routes::inat::callback))
        .route("/api/inat/link", post(routes::inat::link_from_app))
        .route(
            "/api/inat/account",
            get(routes::inat::get_account).delete(routes::inat::delete_account),
        )
        .route("/api/inat/crosspost", post(routes::inat::create_crosspost))
        .route(
            "/api/inat/crosspost/{*uri}",
            get(routes::inat::get_crosspost),
        )
        // Actors
        // Species identification
        .route("/api/species-id", post(routes::species_id::identify))
        .route("/api/species-id/status", get(routes::species_id::status))
        .route("/api/status", get(routes::status::get_status))
        .route(
            "/api/csp-report",
            post(routes::csp_report::csp_report)
                .layer(DefaultBodyLimit::max(routes::csp_report::MAX_REPORT_BYTES)),
        )
        // Taxonomy
        .route("/api/taxa/search", get(routes::taxonomy::search))
        .route("/api/taxa/validate", get(routes::taxonomy::validate))
        .route(
            "/api/taxa/{kingdom}/{name}",
            get(routes::taxonomy::get_taxon_by_kingdom_name),
        )
        .route(
            "/api/taxa/{kingdom}/{name}/children",
            get(routes::taxonomy::get_children_by_kingdom_name),
        )
        .route(
            "/api/taxa/{kingdom}/{name}/occurrences",
            get(routes::taxonomy::get_taxon_occurrences_by_kingdom_name),
        )
        .route("/api/taxa/{id}", get(routes::taxonomy::get_taxon_by_id))
        .route(
            "/api/taxa/{id}/occurrences",
            get(routes::taxonomy::get_taxon_occurrences_by_id),
        )
        // HTML admin browser (axum-admin), gated by AdminAuth. The legacy
        // `/admin` React page and `/admin/collections|tables` JSON API
        // were folded into this in #475's follow-up — `/admin` redirects
        // here so old bookmarks keep working.
        .route("/admin", get(routes::admin_browse::redirect_to_browse))
        .nest_service("/admin/browse", routes::admin_browse::router(state.clone()))
        // Media (blob/thumb cache, formerly observing-media-proxy)
        .route(
            "/api/media/heic-to-jpeg",
            // Raw HEIC bytes rather than base64 JSON; a large phone photo is
            // ~5-10MB.
            post(routes::heic::heic_to_jpeg).layer(DefaultBodyLimit::max(25 * 1024 * 1024)),
        )
        .route("/media/health", get(routes::media::health))
        .route(
            "/media/blob/{did}/{cid}",
            get(routes::media::get_blob).layer(media_limit.clone()),
        )
        .route(
            "/media/thumb/{did}/{cid}",
            get(routes::media::get_thumb).layer(media_limit),
        )
        // OpenAPI spec and a Swagger UI to browse it
        .merge(SwaggerUi::new("/api/docs").url("/api/openapi.json", openapi::ApiDoc::openapi()))
        // What Cloud Tasks calls, on the private worker only
        .merge(if task_routes {
            info!("Serving task routes");
            routes::tasks::router()
        } else {
            Router::new()
        })
        .layer(DefaultBodyLimit::max(150 * 1024 * 1024)) // 150MB for base64-encoded images
        .layer(CompressionLayer::new())
        .layer(axum_middleware::from_fn({
            let policy = Arc::new(middleware::OriginPolicy::new(
                cors_origins,
                state.public_url.as_deref(),
            ));
            move |req, next| middleware::check_origin(policy.clone(), req, next)
        }))
        .layer(cors)
        .layer(axum_middleware::map_response({
            let is_production = state.public_url.is_some();
            move |response| middleware::security_headers(response, is_production)
        }))
        .with_state(state)
}

/// Every route that needs sign-in rejects a missing, forged, expired or
/// otherwise unusable credential. Which routes need sign-in comes from the
/// OpenAPI doc (an operation whose `security` has no anonymous option), plus
/// [`UNDOCUMENTED_SIGNED_IN`] for routes the doc leaves out.
/// [`every_route_is_classified`] makes sure a new route lands in one or the
/// other.
#[cfg(test)]
mod auth_tests {
    use std::collections::BTreeSet;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::Value;
    use sqlx::PgPool;
    use tower::ServiceExt;

    use super::*;
    use crate::auth::{
        create_session, hash_session_token, new_session_token, LEGACY_SESSION_COOKIE,
        SESSION_COOKIE,
    };
    use crate::test_db;

    /// Routes that need sign-in but aren't in the OpenAPI doc, as
    /// (method, path as the router writes it).
    const UNDOCUMENTED_SIGNED_IN: &[(&str, &str)] = &[
        ("GET", "/api/inat/authorize"),
        ("POST", "/api/inat/link"),
        ("GET", "/api/inat/account"),
        ("DELETE", "/api/inat/account"),
        ("POST", "/api/inat/crosspost"),
        ("GET", "/api/inat/crosspost/{*uri}"),
        // The admin browser; also needs the DID in ADMIN_DIDS (see
        // `admin_needs_an_admin`).
        ("GET", "/admin/browse"),
    ];

    /// Routes left out of the OpenAPI doc that anyone may call.
    const UNDOCUMENTED_PUBLIC: &[&str] = &[
        // Redirects to /admin/browse.
        "/admin",
        // iNaturalist sends the browser back here. It looks up the signed-in
        // user itself and redirects with an error marker without one.
        "/api/inat/callback",
    ];

    /// Routes that need sign-in but accept an appview session whose atproto
    /// OAuth session is gone, because they only read the index and never
    /// act on the user's PDS.
    const APP_SESSION_IS_ENOUGH: &[(&str, &str)] = &[("GET", "/api/feeds/home")];

    const ALICE: &str = "did:plc:alice";
    const BOB: &str = "did:plc:bob";

    /// An appview session plus the atproto OAuth session behind it, as the
    /// OAuth callback leaves them. Returns the session token.
    async fn sign_in(pool: &PgPool, did: &str) -> String {
        observing_db::oauth::set_session(pool, did, "{}")
            .await
            .unwrap();
        create_session(pool, did).await.unwrap()
    }

    /// `(method, path)` of every operation the OpenAPI doc says needs a
    /// session, with paths as the doc writes them.
    fn documented_signed_in() -> Vec<(String, String)> {
        let doc = serde_json::to_value(openapi::ApiDoc::openapi()).unwrap();
        let mut routes = Vec::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                let Some(security) = op.get("security").and_then(Value::as_array) else {
                    continue;
                };
                // `{}` is the anonymous option: sign-in is optional.
                let anonymous_ok = security
                    .iter()
                    .any(|req| req.as_object().is_some_and(|o| o.is_empty()));
                if !security.is_empty() && !anonymous_ok {
                    routes.push((method.to_uppercase(), path.clone()));
                }
            }
        }
        routes
    }

    fn signed_in_routes() -> Vec<(String, String)> {
        let mut routes = documented_signed_in();
        routes.extend(
            UNDOCUMENTED_SIGNED_IN
                .iter()
                .map(|(m, p)| (m.to_string(), p.to_string())),
        );
        routes
    }

    /// A concrete request path: each `{param}` / `{*param}` becomes `x`.
    /// Sign-in is checked before any parameter is parsed.
    fn concrete(path: &str) -> String {
        path.split('/')
            .map(|seg| if seg.starts_with('{') { "x" } else { seg })
            .collect::<Vec<_>>()
            .join("/")
    }

    async fn status(
        app: &Router,
        method: &str,
        path: &str,
        header: Option<(&str, String)>,
    ) -> StatusCode {
        let mut req = Request::builder().method(method).uri(concrete(path));
        if let Some((name, value)) = header {
            req = req.header(name, value);
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        res.status()
    }

    /// The credentials that must not sign anyone in, by name.
    async fn bad_credentials(pool: &PgPool) -> Vec<(&'static str, Option<(&'static str, String)>)> {
        let cookie = |name: &str, value: &str| Some(("cookie", format!("{name}={value}")));

        // A real session that has expired. Made last: starting a session
        // deletes expired ones.
        let expired = new_session_token();
        observing_db::app_sessions::create(
            pool,
            &hash_session_token(&expired),
            ALICE,
            chrono::Utc::now() - chrono::Duration::minutes(1),
        )
        .await
        .unwrap();

        vec![
            ("no credential", None),
            (
                "unknown session cookie",
                cookie(SESSION_COOKIE, &new_session_token()),
            ),
            (
                "unknown Bearer token",
                Some(("authorization", format!("Bearer {}", new_session_token()))),
            ),
            (
                "empty Bearer token",
                Some(("authorization", "Bearer ".into())),
            ),
            (
                "Basic credentials",
                Some(("authorization", "Basic YWxpY2U6eA==".into())),
            ),
            ("the DID as a session cookie", cookie(SESSION_COOKIE, ALICE)),
            (
                "the DID as the retired cookie",
                cookie(LEGACY_SESSION_COOKIE, ALICE),
            ),
            ("expired session", cookie(SESSION_COOKIE, &expired)),
        ]
    }

    #[test]
    fn the_doc_and_the_list_find_signed_in_routes() {
        // Guards the OpenAPI reading above: if it silently found nothing,
        // the database test would pass without checking anything.
        let documented = documented_signed_in();
        assert!(
            documented.len() >= 15,
            "only {} documented signed-in operations found",
            documented.len()
        );
        assert!(documented.contains(&("POST".into(), "/api/occurrences".into())));
        assert!(
            !documented.iter().any(|(_, p)| p == "/oauth/me"),
            "sign-in is optional there"
        );
    }

    /// Every path the router mounts is either in the OpenAPI doc (which says
    /// whether it needs sign-in) or in one of the lists above. A new route
    /// that's in neither fails here, so it can't skip the auth checks.
    #[test]
    fn every_route_is_classified() {
        let source = include_str!("router.rs");
        let source = &source[..source.find("#[cfg(test)]").unwrap()];
        let mut mounted = BTreeSet::new();
        for call in [".route(", ".nest_service("] {
            for (i, _) in source.match_indices(call) {
                let rest = source[i + call.len()..].trim_start();
                let path = rest.strip_prefix('"').and_then(|r| r.split('"').next());
                mounted.insert(
                    path.expect("route path is a string literal")
                        .replace("{*", "{"),
                );
            }
        }
        assert!(mounted.len() >= 50, "found only {} routes", mounted.len());

        let doc = serde_json::to_value(openapi::ApiDoc::openapi()).unwrap();
        let documented: BTreeSet<String> =
            doc["paths"].as_object().unwrap().keys().cloned().collect();
        let listed: BTreeSet<String> = UNDOCUMENTED_SIGNED_IN
            .iter()
            .map(|(_, p)| p.replace("{*", "{"))
            .chain(UNDOCUMENTED_PUBLIC.iter().map(|p| p.to_string()))
            .collect();

        let unclassified: Vec<_> = mounted
            .iter()
            .filter(|p| !documented.contains(*p) && !listed.contains(*p))
            .collect();
        assert!(
            unclassified.is_empty(),
            "routes in neither the OpenAPI doc nor UNDOCUMENTED_*: {unclassified:?}"
        );
        let stale: Vec<_> = listed.difference(&mounted).collect();
        assert!(
            stale.is_empty(),
            "listed routes the router doesn't mount: {stale:?}"
        );
    }

    #[tokio::test]
    async fn signed_in_routes_reject_bad_credentials() {
        let Some(db) = test_db::scratch().await else {
            return;
        };
        let mut state = AppState::for_tests(db.pool.clone());
        state.admin_dids = vec![ALICE.into()];
        let app = api(state, &[], false);

        // A real sign-in, so the routes fail below for the credential, not
        // because no session would ever work.
        let token = sign_in(&db.pool, ALICE).await;
        for header in [
            Some(("cookie", format!("{SESSION_COOKIE}={token}"))),
            Some(("authorization", format!("Bearer {token}"))),
        ] {
            assert_eq!(
                status(
                    &app,
                    "GET",
                    "/api/notifications/unread-count",
                    header.clone()
                )
                .await,
                StatusCode::OK,
                "{header:?}"
            );
        }

        // An appview session whose atproto OAuth session is gone (revoked,
        // or never finished): the PDS can't be reached as this user.
        let orphan = create_session(&db.pool, BOB).await.unwrap();

        let routes = signed_in_routes();
        for (method, path) in APP_SESSION_IS_ENOUGH {
            assert!(
                routes.contains(&(method.to_string(), path.to_string())),
                "APP_SESSION_IS_ENOUGH names {method} {path}, which isn't a signed-in route"
            );
        }
        let mut failures = Vec::new();
        for (name, header) in bad_credentials(&db.pool).await {
            for (method, path) in &routes {
                let got = status(&app, method, path, header.clone()).await;
                if got != StatusCode::UNAUTHORIZED {
                    failures.push(format!("{method} {path} with {name}: {got}"));
                }
            }
        }
        for (method, path) in &routes {
            if APP_SESSION_IS_ENOUGH.contains(&(method.as_str(), path.as_str())) {
                continue;
            }
            let got = status(
                &app,
                method,
                path,
                Some(("cookie", format!("{SESSION_COOKIE}={orphan}"))),
            )
            .await;
            if got != StatusCode::UNAUTHORIZED {
                failures.push(format!(
                    "{method} {path} with a session but no OAuth session: {got}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        db.drop().await;
    }

    #[tokio::test]
    async fn admin_needs_an_admin() {
        let Some(db) = test_db::scratch().await else {
            return;
        };
        let mut state = AppState::for_tests(db.pool.clone());
        state.admin_dids = vec![ALICE.into()];
        let app = api(state, &[], false);

        let bob = sign_in(&db.pool, BOB).await;
        assert_eq!(
            status(
                &app,
                "GET",
                "/admin/browse",
                Some(("cookie", format!("{SESSION_COOKIE}={bob}")))
            )
            .await,
            StatusCode::FORBIDDEN
        );
        db.drop().await;
    }
}
