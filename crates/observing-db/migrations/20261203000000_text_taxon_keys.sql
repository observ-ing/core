-- Store taxon keys as source-prefixed text instead of GBIF integers.
--
-- Every key column in `taxa`, plus `identifications.accepted_taxon_key`,
-- becomes TEXT holding `<source>:<id>`: `gbif:2880791` for a GBIF Backbone
-- usage, and later `col:7NFHZ` for a Catalogue of Life usage. COL's ids are
-- alphanumeric, so they can't share a BIGINT column, and the prefix keeps the
-- two sources from colliding on the same id. Existing keys are all GBIF and
-- are rewritten in place; nothing reads differently afterwards.
--
-- `community_ids` selects `identifications.accepted_taxon_key`, which blocks
-- the type change, so it is dropped first and rebuilt unchanged (same
-- definition and indexes as 20260506000000_community_ids_via_taxa.sql).

DROP MATERIALIZED VIEW IF EXISTS ingester.community_ids;

ALTER TABLE ingester.taxa
    ALTER COLUMN taxon_key          TYPE TEXT USING 'gbif:' || taxon_key,
    ALTER COLUMN accepted_taxon_key TYPE TEXT USING 'gbif:' || accepted_taxon_key,
    ALTER COLUMN parent_key         TYPE TEXT USING 'gbif:' || parent_key,
    ALTER COLUMN kingdom_key        TYPE TEXT USING 'gbif:' || kingdom_key,
    ALTER COLUMN phylum_key         TYPE TEXT USING 'gbif:' || phylum_key,
    ALTER COLUMN class_key          TYPE TEXT USING 'gbif:' || class_key,
    ALTER COLUMN order_key          TYPE TEXT USING 'gbif:' || order_key,
    ALTER COLUMN family_key         TYPE TEXT USING 'gbif:' || family_key,
    ALTER COLUMN genus_key          TYPE TEXT USING 'gbif:' || genus_key,
    ALTER COLUMN species_key        TYPE TEXT USING 'gbif:' || species_key;

ALTER TABLE ingester.identifications
    ALTER COLUMN accepted_taxon_key TYPE TEXT USING 'gbif:' || accepted_taxon_key;

-- Postgres casts an integer parameter to text on assignment, so code still
-- binding the old BIGINT keys (e.g. a resolver pass running between this
-- migration and the deploy) would write a bare `2880791`. Reject those.
ALTER TABLE ingester.taxa
    ADD CONSTRAINT taxa_taxon_key_prefixed
    CHECK (taxon_key ~ '^[a-z]+:.+');
ALTER TABLE ingester.identifications
    ADD CONSTRAINT identifications_accepted_taxon_key_prefixed
    CHECK (accepted_taxon_key ~ '^[a-z]+:.+');

CREATE MATERIALIZED VIEW ingester.community_ids AS
WITH latest_ids AS (
    SELECT DISTINCT ON (did, subject_uri)
        subject_uri, scientific_name, kingdom, accepted_taxon_key
    FROM ingester.identifications
    ORDER BY did, subject_uri, date_identified DESC
),
votes AS (
    SELECT
        subject_uri,
        scientific_name,
        kingdom,
        accepted_taxon_key,
        COUNT(*) AS id_count
    FROM latest_ids
    GROUP BY subject_uri, scientific_name, kingdom, accepted_taxon_key
)
SELECT DISTINCT ON (o.uri)
    o.uri AS occurrence_uri,
    v.scientific_name,
    v.kingdom,
    v.accepted_taxon_key,
    v.id_count
FROM ingester.occurrences o
JOIN votes v ON v.subject_uri = o.uri
ORDER BY o.uri, v.id_count DESC, v.scientific_name;

CREATE UNIQUE INDEX community_ids_occurrence_uri_idx
    ON ingester.community_ids (occurrence_uri);

CREATE INDEX community_ids_accepted_taxon_key_idx
    ON ingester.community_ids (accepted_taxon_key)
    WHERE accepted_taxon_key IS NOT NULL;

-- Hand the view back to the runtime role that refreshes it, as
-- 20260506000000_community_ids_via_taxa.sql does.
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'ingester_runtime') THEN
        EXECUTE 'ALTER MATERIALIZED VIEW ingester.community_ids OWNER TO ingester_runtime';
    END IF;
END $$;
