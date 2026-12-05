mod auth;
mod config;
mod constants;
mod enrichment;
mod error;
mod heic;
mod inat;
mod media;
mod middleware;
mod oauth_store;
mod openapi;
mod rate_limit;
mod resolver;
mod responses;
mod router;
mod routes;
mod service_status;
mod species_id_client;
mod state;
mod taxonomy;
mod taxonomy_client;
#[cfg(test)]
mod test_db;
mod validation;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::middleware as axum_middleware;
use axum::response::IntoResponse;
use observing_bootstrap::db::PoolConfig;
use tower_http::services::{ServeDir, ServeFile};
use tracing::{info, warn};

use config::Config;
use species_id_client::SpeciesIdClient;
use state::AppState;
use taxonomy_client::TaxonomyClient;

#[tokio::main]
async fn main() {
    // Initialize tracing. The resolution pass (observing_resolve_taxa) runs
    // in-process on the worker, and logs what it couldn't resolve.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "observing_appview=info,observing_tasks=info,observing_resolve_taxa=info".into()
            }),
        )
        .json()
        .init();

    let config = Config::from_env();
    info!(port = config.port, "Starting observing-appview");

    // Connect to database
    let pool = PoolConfig::service()
        .connect(&config.database_url)
        .await
        .expect("Failed to connect to database");

    // Create OAuth client
    let oauth_client =
        state::create_oauth_client(pool.clone(), config.public_url.as_deref(), config.port);

    // Cold-start estimates (boot + first inference) for the status endpoint's
    // countdown, measured on Cloud Run gen2: ViT-H is ready in ~20s and
    // answers a cold identify in ~21s; ViT-L is ready in ~12s. Rounded up so
    // the countdown tends to finish after the suggestions arrive, not before.
    let species_id = config
        .species_id_service_url
        .as_deref()
        .map(|url| Arc::new(SpeciesIdClient::new(url, Duration::from_secs(25))));

    let species_id_live = config
        .species_id_live_service_url
        .as_deref()
        .map(|url| Arc::new(SpeciesIdClient::new(url, Duration::from_secs(15))));

    let service_status = config
        .gcp_project_id
        .as_deref()
        .map(|project_id| Arc::new(service_status::ServiceStatusClient::new(project_id)));

    let media = media::MediaCache::from_env(config.public_url.is_some()).await;

    let inat = config.inat.clone().map(|inat_config| {
        Arc::new(inat::Inat::new(
            inat_config,
            config.public_url.as_deref(),
            config.port,
        ))
    });

    let tasks = observing_tasks::Tasks::from_env()
        .await
        .unwrap_or_else(|e| {
            warn!(error = %e, "Could not set up background tasks; not queuing any");
            observing_tasks::Tasks::off()
        });

    // Only the worker writes the ingester schema, as its own role.
    let ingester_pool = match (&config.ingester_database_url, config.task_routes) {
        (Some(url), true) => Some(
            PoolConfig::worker()
                .connect(url)
                .await
                .expect("Failed to connect to database as the ingester role"),
        ),
        _ => None,
    };

    let state = AppState {
        pool,
        resolver: Arc::new(atproto_identity::IdentityResolver::from_env()),
        taxonomy: Arc::new(TaxonomyClient::new(config.taxonomy_source)),
        species_id,
        species_id_live,
        service_status,
        oauth_client: Arc::new(oauth_client),
        media,
        heic: Arc::new(heic::HeicConverter::from_env()),
        pds_upload_limits: routes::upload_limit::new_pds_upload_limits(),
        public_url: config.public_url.clone(),
        app_redirect_uris: config.app_redirect_uris.clone(),
        hidden_dids: config.hidden_dids.clone(),
        admin_dids: config.admin_dids.clone(),
        ingester_url: config.ingester_url.clone(),
        inat: inat.clone(),
        tasks: Arc::new(tasks),
        ingester_pool,
        taxonomy_source: config.taxonomy_source,
    };

    if inat.is_some() {
        info!("iNaturalist cross-posting enabled");
    }

    let app = router::api(state, &config.cors_origins, config.task_routes);

    // Serve the frontend: use pre-built static files if available, otherwise proxy to Vite
    let built_public = std::env::var("PUBLIC_PATH")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../dist/public")
                .canonicalize()
                .ok()
        });

    let app = match built_public {
        Some(path) => {
            info!(path = %path.display(), "Serving pre-built frontend");
            let fallback = ServeDir::new(&path).fallback(ServeFile::new(path.join("index.html")));
            app.fallback_service(fallback)
                .layer(axum_middleware::from_fn(middleware::static_cache_control))
                .layer(axum_middleware::map_response({
                    let policy = middleware::frontend_csp_value(config.public_url.is_some());
                    move |response| middleware::frontend_csp(policy.clone(), response)
                }))
        }
        None => {
            // Where the Vite dev server is listening. Defaults to Vite's usual
            // 5173, but a randomized-port dev stack (scripts/dev.sh) relocates
            // it and sets VITE_DEV_SERVER_URL so this proxy still finds it.
            let vite_url = std::env::var("VITE_DEV_SERVER_URL")
                .unwrap_or_else(|_| "http://localhost:5173".to_string());
            info!(
                vite_url = %vite_url,
                "No pre-built frontend found, proxying to Vite dev server"
            );
            let client = reqwest::Client::new();
            app.fallback(move |req: axum::extract::Request| {
                let client = client.clone();
                let vite_url = vite_url.clone();
                async move { vite_proxy(req, &vite_url, &client).await }
            })
        }
    };

    // Surface the app's "front door" URL so humans (and tools) know where to
    // open it. appview is always the front door on `PORT` — NOT the Vite dev
    // server's :5173. In local dev the OAuth callback is registered at
    // 127.0.0.1, so browsing at `localhost` breaks the session cookie origin.
    match &config.public_url {
        Some(url) => info!("Serving at {url}"),
        None => info!(
            "Open the app at http://127.0.0.1:{}  (use 127.0.0.1, not localhost, so OAuth callback cookies match)",
            config.port
        ),
    }

    observing_bootstrap::serve(app, config.port)
        .await
        .expect("Server failed");
}

async fn vite_proxy(
    req: axum::extract::Request,
    vite_base_url: &str,
    client: &reqwest::Client,
) -> axum::response::Response {
    let path_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let target_url = format!("{vite_base_url}{path_query}");

    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);

    let mut builder = client.request(method, &target_url);
    for (name, value) in req.headers() {
        if name != axum::http::header::HOST {
            builder = builder.header(name, value);
        }
    }

    let body_bytes = axum::body::to_bytes(req.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes);
    }

    match builder.send().await {
        Ok(upstream) => {
            let status = axum::http::StatusCode::from_u16(upstream.status().as_u16())
                .unwrap_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
            let mut response = axum::http::Response::builder().status(status);
            for (name, value) in upstream.headers() {
                response = response.header(name, value);
            }
            let bytes = upstream.bytes().await.unwrap_or_default();
            response
                .body(axum::body::Body::from(bytes))
                .unwrap_or_else(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                vite_url = vite_base_url,
                "Failed to proxy request to Vite dev server — is it running?"
            );
            axum::http::StatusCode::BAD_GATEWAY.into_response()
        }
    }
}
