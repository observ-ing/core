use crate::occurrence_versions::Evidence;
use crate::types::{OccurrenceMedia, OccurrenceRow, UpsertOccurrenceParams};
use sqlx::types::Json;

/// Standard SELECT columns for OccurrenceRow in QueryBuilder (runtime) queries.
/// Does not include the SELECT keyword or FROM clause.
/// Use with `concat!` for compile-time string composition:
/// ```ignore
/// concat!("SELECT ", occurrence_columns!(), " FROM occurrences WHERE TRUE")
/// ```
#[macro_export]
macro_rules! occurrence_columns {
    () => {
        r#"
    uri, cid, did, scientific_name, event_date_raw as event_date,
    ST_Y(location::geometry) as latitude,
    ST_X(location::geometry) as longitude,
    coordinate_uncertainty_meters,
    associated_media, external_records, recorded_by,
    taxon_id, taxon_rank, kingdom, phylum, class, "order", family, genus,
    organism_quantity, organism_quantity_type,
    created_at,
    NULL::float8 as distance_meters,
    NULL::text as source
"#
    };
}

/// Upsert an occurrence record.
///
/// On conflict the record's fields replace the stored ones outright, so an
/// edit that removes `organismQuantity`, `externalRecords` or a `*RemarksID`
/// clears them.
/// The exceptions: `associated_media` is kept when the record's media is
/// [`OccurrenceMedia::Unresolved`](crate::types::OccurrenceMedia::Unresolved)
/// (a transient PDS failure during resolution) but cleared when the record has
/// none; `recorded_by`/`taxon_*` are COALESCEd because no current write path
/// sets them, so NULL there never means "cleared".
///
/// Also records this version's [`Evidence`] in `occurrence_versions`. The CID
/// must therefore be the one of the record `p` was parsed from.
pub async fn upsert(
    executor: impl sqlx::PgExecutor<'_>,
    p: &UpsertOccurrenceParams,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        WITH version AS (
            INSERT INTO occurrence_versions (uri, cid, evidence)
            VALUES ($1, $2, $23)
            ON CONFLICT (uri, cid) DO UPDATE SET evidence = EXCLUDED.evidence
            WHERE occurrence_versions.evidence IS DISTINCT FROM EXCLUDED.evidence
        )
        INSERT INTO occurrences (
            uri, cid, did, scientific_name, event_date_start, location,
            coordinate_uncertainty_meters,
            associated_media, recorded_by,
            taxon_id, taxon_rank, kingdom,
            organism_quantity, organism_quantity_type,
            created_at, event_date_raw, event_date_end,
            external_records,
            occurrence_remarks_uri, event_remarks_uri
        ) VALUES (
            $1, $2, $3, $4, $5,
            ST_SetSRID(ST_MakePoint($6, $7), 4326)::geography,
            $8, $9, $10,
            $11, $12, $13,
            $14, $15,
            $16, $17, $18,
            $19,
            $20, $21
        )
        ON CONFLICT (uri) DO UPDATE SET
            cid = $2,
            scientific_name = $4,
            event_date_start = $5,
            event_date_end = $18,
            event_date_raw = $17,
            location = ST_SetSRID(ST_MakePoint($6, $7), 4326)::geography,
            coordinate_uncertainty_meters = $8,
            associated_media = CASE WHEN $22 THEN occurrences.associated_media ELSE $9 END,
            recorded_by = COALESCE($10, occurrences.recorded_by),
            taxon_id = COALESCE($11, occurrences.taxon_id),
            taxon_rank = COALESCE($12, occurrences.taxon_rank),
            kingdom = COALESCE($13, occurrences.kingdom),
            organism_quantity = $14,
            organism_quantity_type = $15,
            external_records = $19,
            occurrence_remarks_uri = $20,
            event_remarks_uri = $21,
            indexed_at = NOW()
        "#,
        p.uri,
        p.cid,
        p.did,
        p.scientific_name as _,
        p.event_date_start as _,
        // ST_MakePoint is STRICT, so a NULL coord propagates through to a
        // NULL location column — that's how survey-based occurrences land
        // with NULL geometry until proper survey resolution fills them in.
        p.longitude as _,
        p.latitude as _,
        p.coordinate_uncertainty_meters as _,
        p.associated_media.entries() as _,
        p.recorded_by as _,
        p.taxon_id as _,
        p.taxon_rank as _,
        p.kingdom as _,
        p.organism_quantity as _,
        p.organism_quantity_type as _,
        p.created_at,
        p.event_date_raw as _,
        p.event_date_end as _,
        p.external_records as _,
        p.occurrence_remarks_uri as _,
        p.event_remarks_uri as _,
        matches!(p.associated_media, OccurrenceMedia::Unresolved),
        Json(Evidence::from_params(p)) as _,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Delete an occurrence. Its recorded versions go with it.
pub async fn delete(executor: impl sqlx::PgExecutor<'_>, uri: &str) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM occurrences WHERE uri = $1", uri)
        .execute(executor)
        .await?;
    Ok(())
}

/// Get a single occurrence by URI
pub async fn get(
    executor: impl sqlx::PgExecutor<'_>,
    uri: &str,
) -> Result<Option<OccurrenceRow>, sqlx::Error> {
    sqlx::query_as!(
        OccurrenceRow,
        r#"
        SELECT
            uri, cid, did, scientific_name,
            event_date_raw as event_date,
            ST_Y(location::geometry) as latitude,
            ST_X(location::geometry) as longitude,
            coordinate_uncertainty_meters,
            associated_media, external_records, recorded_by,
            taxon_id, taxon_rank, kingdom, phylum, class, "order" as order_, family, genus,
            organism_quantity, organism_quantity_type,
            created_at,
            NULL::float8 as distance_meters,
            NULL::text as source
        FROM occurrences
        WHERE uri = $1
        "#,
        uri,
    )
    .fetch_optional(executor)
    .await
}

/// Get occurrences nearby a point
pub async fn get_nearby(
    executor: impl sqlx::PgExecutor<'_>,
    lat: f64,
    lng: f64,
    radius_meters: f64,
    limit: i64,
    offset: i64,
    hidden_dids: &[String],
) -> Result<Vec<OccurrenceRow>, sqlx::Error> {
    sqlx::query_as!(
        OccurrenceRow,
        r#"
        SELECT
            uri, cid, did, scientific_name,
            event_date_raw as event_date,
            ST_Y(location::geometry) as latitude,
            ST_X(location::geometry) as longitude,
            coordinate_uncertainty_meters,
            associated_media, external_records, recorded_by,
            taxon_id, taxon_rank, kingdom, phylum, class, "order" as order_, family, genus,
            organism_quantity, organism_quantity_type,
            created_at,
            ST_Distance(location, ST_SetSRID(ST_MakePoint($2, $1), 4326)::geography) as distance_meters,
            NULL::text as source
        FROM occurrences
        WHERE ST_DWithin(
            location,
            ST_SetSRID(ST_MakePoint($2, $1), 4326)::geography,
            $3
        )
        AND did != ALL($6)
        ORDER BY distance_meters
        LIMIT $4 OFFSET $5
        "#,
        lat,
        lng,
        radius_meters,
        limit,
        offset,
        hidden_dids,
    )
    .fetch_all(executor)
    .await
}

/// Get occurrences within a bounding box
pub async fn get_by_bounding_box(
    executor: impl sqlx::PgExecutor<'_>,
    min_lat: f64,
    min_lng: f64,
    max_lat: f64,
    max_lng: f64,
    limit: i64,
    hidden_dids: &[String],
) -> Result<Vec<OccurrenceRow>, sqlx::Error> {
    sqlx::query_as!(
        OccurrenceRow,
        r#"
        SELECT
            uri, cid, did, scientific_name,
            event_date_raw as event_date,
            ST_Y(location::geometry) as latitude,
            ST_X(location::geometry) as longitude,
            coordinate_uncertainty_meters,
            associated_media, external_records, recorded_by,
            taxon_id, taxon_rank, kingdom, phylum, class, "order" as order_, family, genus,
            organism_quantity, organism_quantity_type,
            created_at,
            NULL::float8 as distance_meters,
            NULL::text as source
        FROM occurrences
        WHERE location && ST_MakeEnvelope($1, $2, $3, $4, 4326)::geography
        AND did != ALL($6)
        LIMIT $5
        "#,
        min_lng,
        min_lat,
        max_lng,
        max_lat,
        limit,
        hidden_dids,
    )
    .fetch_all(executor)
    .await
}

/// Get occurrences feed (chronological, cursor-based)
pub async fn get_feed(
    executor: impl sqlx::PgExecutor<'_>,
    limit: i64,
    cursor: Option<&str>,
    hidden_dids: &[String],
) -> Result<Vec<OccurrenceRow>, sqlx::Error> {
    if let Some(cursor) = cursor {
        sqlx::query_as!(
            OccurrenceRow,
            r#"
            SELECT
                uri, cid, did, scientific_name,
                event_date_raw as event_date,
                ST_Y(location::geometry) as latitude,
                ST_X(location::geometry) as longitude,
                coordinate_uncertainty_meters,
                associated_media, external_records, recorded_by,
                taxon_id, taxon_rank, kingdom, phylum, class, "order" as order_, family, genus,
                organism_quantity, organism_quantity_type,
                created_at,
                NULL::float8 as distance_meters,
                NULL::text as source
            FROM occurrences
            WHERE created_at < ($2::text)::timestamptz
            AND did != ALL($3)
            ORDER BY created_at DESC
            LIMIT $1
            "#,
            limit,
            cursor,
            hidden_dids,
        )
        .fetch_all(executor)
        .await
    } else {
        sqlx::query_as!(
            OccurrenceRow,
            r#"
            SELECT
                uri, cid, did, scientific_name,
                event_date_raw as event_date,
                ST_Y(location::geometry) as latitude,
                ST_X(location::geometry) as longitude,
                coordinate_uncertainty_meters,
                associated_media, external_records, recorded_by,
                taxon_id, taxon_rank, kingdom, phylum, class, "order" as order_, family, genus,
                organism_quantity, organism_quantity_type,
                created_at,
                NULL::float8 as distance_meters,
                NULL::text as source
            FROM occurrences
            WHERE did != ALL($2)
            ORDER BY created_at DESC
            LIMIT $1
            "#,
            limit,
            hidden_dids,
        )
        .fetch_all(executor)
        .await
    }
}
