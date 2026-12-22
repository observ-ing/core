//! What changed on an occurrence since an identification was made (#1213).

use crate::common;

use chrono::{TimeZone, Utc};
use observing_db::occurrence_versions::{changes_since_identifications, EvidenceField};
use observing_db::types::{OccurrenceMedia, UpsertIdentificationParams, UpsertOccurrenceParams};
use observing_db::{identifications, occurrences};

const OCCURRENCE: &str = "at://did:plc:alice/bio.lexicons.temp.v0-1.occurrence/r0";
const IDENTIFICATION: &str = "at://did:plc:bob/bio.lexicons.temp.v0-1.identification/r0";

fn version(cid: &str) -> UpsertOccurrenceParams {
    let start = Utc.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap();
    UpsertOccurrenceParams {
        uri: OCCURRENCE.into(),
        cid: cid.into(),
        did: "did:plc:alice".into(),
        scientific_name: None,
        event_date_start: Some(start),
        event_date_end: Some(start + chrono::Duration::seconds(1)),
        event_date_raw: Some("2026-06-15T10:30:00.000Z".into()),
        longitude: Some(-122.4194),
        latitude: Some(37.7749),
        coordinate_uncertainty_meters: Some(50),
        organism_quantity: None,
        organism_quantity_type: None,
        // Photos count even when their media records couldn't be fetched.
        associated_media: OccurrenceMedia::Unresolved,
        media_uris: vec!["at://did:plc:alice/bio.lexicons.temp.v0-1.media/m0".into()],
        external_records: None,
        occurrence_remarks_uri: None,
        event_remarks_uri: None,
        recorded_by: None,
        taxon_id: None,
        taxon_rank: None,
        kingdom: None,
        created_at: start,
    }
}

async fn identify(pool: &sqlx::PgPool, subject_cid: &str) {
    identifications::upsert(
        pool,
        &UpsertIdentificationParams {
            uri: IDENTIFICATION.into(),
            cid: "bafyidentification".into(),
            did: "did:plc:bob".into(),
            subject_uri: OCCURRENCE.into(),
            subject_cid: subject_cid.into(),
            scientific_name: "Quercus alba".into(),
            taxon_rank: None,
            taxon_id: None,
            date_identified: Utc.with_ymd_and_hms(2026, 6, 16, 8, 30, 0).unwrap(),
            kingdom: None,
            accepted_taxon_key: None,
        },
    )
    .await
    .unwrap();
}

/// `None` when it isn't known what changed.
async fn changes(pool: &sqlx::PgPool) -> Option<Vec<EvidenceField>> {
    changes_since_identifications(pool, &[IDENTIFICATION.to_string()])
        .await
        .unwrap()
        .remove(IDENTIFICATION)
}

#[tokio::test]
async fn reports_the_fields_edited_since_the_pinned_version() {
    let Some(db) = common::scratch().await else {
        return;
    };
    occurrences::upsert(&db.pool, &version("v1")).await.unwrap();
    identify(&db.pool, "v1").await;
    assert_eq!(changes(&db.pool).await, Some(vec![]));

    // The iNaturalist link-back: a new CID, but nothing an ID relies on.
    let mut linked = version("v2");
    linked.external_records = Some(serde_json::json!([{ "uri": "https://example.com/1" }]));
    occurrences::upsert(&db.pool, &linked).await.unwrap();
    assert_eq!(changes(&db.pool).await, Some(vec![]));

    let mut moved = version("v3");
    moved.latitude = Some(40.0);
    moved.media_uris.clear();
    moved.associated_media = OccurrenceMedia::None;
    occurrences::upsert(&db.pool, &moved).await.unwrap();
    assert_eq!(
        changes(&db.pool).await,
        Some(vec![EvidenceField::Location, EvidenceField::Photos])
    );

    // Reconfirming pins the current version.
    identify(&db.pool, "v3").await;
    assert_eq!(changes(&db.pool).await, Some(vec![]));
    db.drop().await;
}

#[tokio::test]
async fn an_unrecorded_pinned_version_is_unknown() {
    let Some(db) = common::scratch().await else {
        return;
    };
    occurrences::upsert(&db.pool, &version("v2")).await.unwrap();
    identify(&db.pool, "v1").await;
    assert_eq!(changes(&db.pool).await, None);
    db.drop().await;
}

#[tokio::test]
async fn deleting_an_occurrence_deletes_its_versions() {
    let Some(db) = common::scratch().await else {
        return;
    };
    occurrences::upsert(&db.pool, &version("v1")).await.unwrap();
    occurrences::upsert(&db.pool, &version("v2")).await.unwrap();
    occurrences::delete(&db.pool, OCCURRENCE).await.unwrap();

    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM occurrence_versions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    db.drop().await;
}
