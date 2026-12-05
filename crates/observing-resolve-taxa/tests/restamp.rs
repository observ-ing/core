//! A restamp pass moves GBIF-keyed identifications to the Catalogue of
//! Life by name (#1140), against a scratch database and a mocked
//! ChecklistBank.
//!
//! Opt-in: set `TEST_DATABASE_URL` to a Postgres server with PostGIS, as for
//! `observing-db`'s database tests. Without it the test passes with a note.

use std::str::FromStr;
use std::time::Duration;

use chrono::{TimeZone, Utc};
use observing_db::identifications;
use observing_db::taxon_key::TaxonKey;
use observing_db::types::UpsertIdentificationParams;
use observing_resolve_taxa::pass::{Clients, Cursor, Options, Outcome};
use observing_resolve_taxa::source::Upstream;
use observing_taxonomy_col::ColUpstream;
use sqlx::postgres::{PgConnectOptions, PgPool};
use sqlx::AssertSqlSafe;
use wikidata_client::WikidataClient;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn identification(
    n: u32,
    name: &str,
    kingdom: Option<&str>,
    key: Option<TaxonKey>,
) -> UpsertIdentificationParams {
    UpsertIdentificationParams {
        uri: format!("at://did:plc:bob/bio.lexicons.temp.v0-1.identification/r{n}"),
        cid: "bafyidentification".into(),
        did: "did:plc:bob".into(),
        subject_uri: format!("at://did:plc:alice/bio.lexicons.temp.v0-1.occurrence/r{n}"),
        subject_cid: "bafyoccurrence".into(),
        scientific_name: name.into(),
        taxon_rank: None,
        taxon_id: None,
        date_identified: Utc.with_ymd_and_hms(2024, 6, 15, 8, 30, 0).unwrap(),
        kingdom: kingdom.map(str::to_string),
        accepted_taxon_key: key,
    }
}

async fn key_of(pool: &PgPool, n: u32) -> Option<TaxonKey> {
    sqlx::query_scalar("SELECT accepted_taxon_key FROM identifications WHERE uri = $1")
        .bind(format!(
            "at://did:plc:bob/bio.lexicons.temp.v0-1.identification/r{n}"
        ))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn mount_match(server: &MockServer, name: &str, body: &str) {
    Mock::given(method("GET"))
        .and(path("/dataset/3LXR/match/nameusage"))
        .and(query_param("scientificName", name))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
        .mount(server)
        .await;
}

#[tokio::test]
async fn restamp_moves_gbif_keys_to_col_by_name() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("skipping: set TEST_DATABASE_URL to run database tests");
        return;
    };
    let server_opts = PgConnectOptions::from_str(&url).unwrap();
    let server = PgPool::connect_with(server_opts.clone()).await.unwrap();
    let db = format!("observing_restamp_test_{}", std::process::id());
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE \"{db}\"")))
        .execute(&server)
        .await
        .unwrap();
    let opts = server_opts.database(&db);
    // The migrations set the search_path for connections opened afterwards.
    let migrate = PgPool::connect_with(opts.clone()).await.unwrap();
    observing_db::migrate::migrate(&migrate).await.unwrap();
    migrate.close().await;
    let pool = PgPool::connect_with(opts).await.unwrap();

    // The Backbone's Oniscidea, a snail genus; a name COL lacks; one
    // already on COL; one not keyed at all.
    for p in [
        identification(
            1,
            "Oniscidea",
            Some("Animalia"),
            Some(TaxonKey::gbif(6104825)),
        ),
        identification(2, "Nonexistens fakeii", None, Some(TaxonKey::gbif(1))),
        identification(3, "Puma concolor", None, Some(TaxonKey::col("4QHKG"))),
        identification(4, "Felis concolor", None, None),
    ] {
        identifications::upsert(&pool, &p).await.unwrap();
    }

    let checklistbank = MockServer::start().await;
    mount_match(
        &checklistbank,
        "Oniscidea",
        include_str!("../../observing-taxonomy-col/fixtures/match_oniscidea_animalia.json"),
    )
    .await;
    mount_match(
        &checklistbank,
        "Nonexistens fakeii",
        include_str!("../../observing-taxonomy-col/fixtures/match_nonexistens_fakeii.json"),
    )
    .await;

    let clients = Clients {
        pool: pool.clone(),
        upstream: Upstream::Col(ColUpstream::with_base_url(&checklistbank.uri())),
        wikidata: WikidataClient::new(),
    };
    let report = clients
        .run_pass(
            Cursor::Restamp { after: None },
            &Options {
                rate_limit: Duration::ZERO,
                limit: None,
                dry_run: false,
                deadline: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(report.outcome, Outcome::Complete);
    assert_eq!(report.updated_rows, 1);
    assert_eq!(key_of(&pool, 1).await, Some(TaxonKey::col("7NFHZ")));
    assert_eq!(key_of(&pool, 2).await, Some(TaxonKey::gbif(1)));
    assert_eq!(key_of(&pool, 3).await, Some(TaxonKey::col("4QHKG")));
    assert_eq!(key_of(&pool, 4).await, None);
    // Only the names keyed to GBIF were looked up.
    let asked: Vec<String> = checklistbank
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter_map(|r| {
            r.url
                .query_pairs()
                .find(|(k, _)| k == "scientificName")
                .map(|(_, v)| v.into_owned())
        })
        .collect();
    assert!(
        asked
            .iter()
            .all(|n| n == "Oniscidea" || n == "Nonexistens fakeii"),
        "{asked:?}"
    );

    pool.close().await;
    sqlx::query(AssertSqlSafe(format!(
        "DROP DATABASE \"{db}\" WITH (FORCE)"
    )))
    .execute(&server)
    .await
    .unwrap();
}
