-- Keep the parts of each occurrence version that an identification relies on
-- (#1213).
--
-- An identification pins the CID of the occurrence version it was based on,
-- but `occurrences` holds only the latest version and a PDS doesn't serve
-- older ones. Comparing CIDs isn't enough to tell whether an ID may no longer
-- hold: any edit changes the CID, including the iNaturalist link-back, a new
-- remark, or a new accepted identification. So the ingester records each
-- version's `evidence` (date, location, organism quantity and photos; see
-- `observing_db::occurrence_versions::Evidence`), for the appview to compare
-- the pinned version with the current one.
--
-- Versions are only written along with their occurrence (`occurrences::upsert`),
-- so unlike the firehose-delivered references dropped in 20260602000000 an FK
-- is safe here. It deletes the versions with the occurrence.
--
-- Lives in the `ingester` schema, so ALTER DEFAULT PRIVILEGES from
-- 20260428000001 grants ingester_runtime full CRUD and appview_runtime SELECT.

CREATE TABLE IF NOT EXISTS ingester.occurrence_versions (
    uri      TEXT        NOT NULL REFERENCES ingester.occurrences (uri) ON DELETE CASCADE,
    cid      TEXT        NOT NULL,
    evidence JSONB       NOT NULL,
    seen_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (uri, cid)
);

-- Seed the versions current today, so edits from here on can be compared.
-- `photos` is left out, meaning unknown: `associated_media` may lack photos
-- that couldn't be resolved, or be left over from an earlier version. `task-runner
-- backfill-occurrences --all` re-reads the records and fills it in.
INSERT INTO ingester.occurrence_versions (uri, cid, evidence)
SELECT
    uri,
    cid,
    jsonb_strip_nulls(jsonb_build_object(
        'eventDate', event_date_raw,
        'eventDateStart', event_date_start,
        'eventDateEnd', event_date_end,
        'latitude', ST_Y(location::geometry),
        'longitude', ST_X(location::geometry),
        'coordinateUncertaintyMeters', coordinate_uncertainty_meters,
        'organismQuantity', organism_quantity,
        'organismQuantityType', organism_quantity_type
    ))
FROM ingester.occurrences
ON CONFLICT (uri, cid) DO NOTHING;
