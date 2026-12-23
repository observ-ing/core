use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use atproto_identity::{IdentityResolver, Profile};
use observing_db::identifications::CommunityId;
use observing_db::occurrence_versions::{self, EvidenceField};
use observing_db::quality::QualityIssue;
use observing_db::taxon_uri::{self, TaxonRef};
use observing_db::types::{CommentRow, IdentificationRow, InteractionRow, OccurrenceRow};
use serde::Serialize;
use sqlx::PgPool;
use tracing::warn;
use ts_rs::TS;
use utoipa::ToSchema;

use crate::taxonomy_client::{TaxonDetail, TaxonomyClient};
use crate::validation::normalize_license;

/// Enriched occurrence ready for API response
#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "Occurrence", export_to = "bindings/")]
#[schema(as = Occurrence)]
pub struct OccurrenceResponse {
    pub uri: String,
    pub cid: String,
    pub observer: ProfileSummary,
    #[ts(optional)]
    pub community_id: Option<String>,
    #[ts(optional)]
    pub effective_taxonomy: Option<EffectiveTaxonomy>,
    #[ts(type = "number")]
    pub identification_count: i64,
    /// NULL on survey-based occurrences whose `eventDate` lives on the
    /// referenced survey record we don't yet ingest. The explore page
    /// renders a placeholder rather than dropping the observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<LocationResponse>,
    /// Darwin Core dwc:organismQuantity — free text (an int/float, or
    /// categorical like "many"/"10-100").
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub organism_quantity: Option<String>,
    /// Darwin Core dwc:organismQuantityType — open vocabulary
    /// ("individuals", "percent-cover", ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub organism_quantity_type: Option<String>,
    /// Darwin Core dwc:occurrenceRemarks — the observer's own notes on the
    /// organism, from the remark record the occurrence references.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub occurrence_remarks: Option<String>,
    /// Darwin Core dwc:eventRemarks — the observer's notes on the time and
    /// place, resolved the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_remarks: Option<String>,
    pub images: Vec<OccurrenceImage>,
    /// References to this same occurrence on other platforms, straight from
    /// the record. Empty for the overwhelming majority of observations.
    pub external_records: Vec<ExternalRecord>,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub like_count: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub viewer_has_liked: Option<bool>,
    /// Empty means the observation is "verifiable" — pass `?quality=verifiable`
    /// on feed requests to filter to just those rows.
    pub quality_issues: Vec<QualityIssue>,
}

impl OccurrenceResponse {
    /// Keyset-pagination cursor for the feeds: `created_at` paired with the
    /// unique `uri` tiebreaker, matching the feed `ORDER BY (created_at DESC,
    /// uri DESC)`. `created_at` alone is not unique, so a timestamp-only cursor
    /// skips or duplicates rows that share a timestamp. The db side decodes
    /// this in `observing_db::feeds::push_keyset_cursor`.
    pub fn feed_cursor(&self) -> String {
        format!("{}|{}", self.created_at, self.uri)
    }
}

/// A single image attached to an occurrence, with the license URI the uploader
/// chose (when one is recorded on the underlying media record).
#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct OccurrenceImage {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub license: Option<String>,
}

/// A reference to this occurrence as held by another service — an iNaturalist
/// observation, a record in another AT Protocol lexicon, and so on. Passed
/// through verbatim: the appview neither resolves nor validates the target.
#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct ExternalRecord {
    pub uri: String,
    /// Short service identifier from the record (`inaturalist`, `bugguide`, an
    /// AT Protocol app name, ...). The lexicon's known values are not
    /// exhaustive, so clients must handle unfamiliar ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "Profile", export_to = "bindings/")]
#[schema(as = Profile)]
pub struct ProfileSummary {
    pub did: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub avatar: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "Location", export_to = "bindings/")]
#[schema(as = Location)]
pub struct LocationResponse {
    pub latitude: f64,
    pub longitude: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub uncertainty_meters: Option<i32>,
}

#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct EffectiveTaxonomy {
    pub scientific_name: String,
    /// Stable URI for the taxon (e.g. `https://www.gbif.org/species/{key}`),
    /// as Darwin Core dwc:taxonID. Lets clients link the exact taxon when the
    /// name alone is ambiguous.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub taxon_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub vernacular_name: Option<String>,
    /// Lowercase Darwin Core rank of `scientific_name` (e.g. "genus", "species").
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rank: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kingdom: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phylum: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub genus: Option<String>,
}

/// Enriched identification with profile info
#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "Identification", export_to = "bindings/")]
#[schema(as = Identification)]
pub struct EnrichedIdentification {
    #[serde(flatten)]
    pub row: IdentificationRow,
    pub identifier: ProfileSummary,
    /// What the observer has changed on the occurrence since the version this
    /// identification was based on. Empty when nothing it relies on changed;
    /// absent when that isn't known.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub changed_since_id: Option<Vec<EvidenceField>>,
}

/// Enriched comment with profile info
#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "Comment", export_to = "bindings/")]
#[schema(as = Comment)]
pub struct EnrichedComment {
    #[serde(flatten)]
    pub row: CommentRow,
    pub commenter: ProfileSummary,
}

/// Enriched interaction with profile info
#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct EnrichedInteraction {
    #[serde(flatten)]
    pub row: InteractionRow,
    pub creator: ProfileSummary,
}

fn profile_summary(did: &str, profiles: &HashMap<String, Arc<Profile>>) -> ProfileSummary {
    if let Some(p) = profiles.get(did) {
        ProfileSummary {
            did: p.did.clone(),
            handle: Some(p.handle.clone()),
            display_name: p.display_name.clone(),
            avatar: p.avatar.clone(),
        }
    } else {
        ProfileSummary {
            did: did.to_string(),
            handle: None,
            display_name: None,
            avatar: None,
        }
    }
}

/// The sole producer of `OccurrenceImage`, and therefore the one place every
/// license value passes through on its way to a client. Media records written
/// before the lexicon moved to license URIs still hold SPDX identifiers in their
/// author's PDS — and `associated_media` is re-derived from those records on
/// every re-ingest — so the upgrade happens here rather than in the database.
/// Values we don't recognize pass through untouched: a third-party client may
/// have written something outside our list, and showing it beats dropping it.
fn extract_images(row: &OccurrenceRow) -> Vec<OccurrenceImage> {
    row.blob_entries()
        .iter()
        .map(|blob| OccurrenceImage {
            url: format!("/media/blob/{}/{}", row.did, blob.image.ref_.cid()),
            license: blob.license.as_deref().map(|license| {
                normalize_license(license)
                    .map(str::to_string)
                    .unwrap_or_else(|| license.to_string())
            }),
        })
        .collect()
}

/// Enrich a batch of occurrences with profiles, likes, community IDs, and taxonomy
pub async fn enrich_occurrences(
    pool: &PgPool,
    resolver: &IdentityResolver,
    taxonomy: &TaxonomyClient,
    rows: &[OccurrenceRow],
    viewer_did: Option<&str>,
) -> Vec<OccurrenceResponse> {
    if rows.is_empty() {
        return Vec::new();
    }

    let uris: Vec<String> = rows.iter().map(|r| r.uri.clone()).collect();
    let dids_vec: Vec<String> = rows.iter().map(|r| r.did.clone()).collect();

    // Stage 1: Batch-fetch all DB data and resolve observer profiles
    // concurrently — the profile lookup is an outbound HTTP call that doesn't
    // depend on any of the DB results.
    let (like_counts, viewer_likes, community_ids, identifications_by_uri, remarks, profiles) = tokio::join!(
        async {
            observing_db::likes::get_counts_for_occurrences(pool, &uris)
                .await
                .unwrap_or_default()
        },
        async {
            if let Some(did) = viewer_did {
                observing_db::likes::get_user_like_statuses(pool, &uris, did)
                    .await
                    .unwrap_or_default()
            } else {
                HashSet::new()
            }
        },
        async {
            observing_db::identifications::get_community_ids_for_occurrences(pool, &uris)
                .await
                .unwrap_or_default()
        },
        async {
            observing_db::identifications::get_for_subjects_batch(pool, &uris)
                .await
                .unwrap_or_default()
        },
        async {
            observing_db::remarks::get_for_occurrences(pool, &uris)
                .await
                .unwrap_or_default()
        },
        resolver.get_profiles(&dids_vec),
    );
    let remark_body = |occurrence_uri: &str, dwc_term: &str| {
        remarks
            .iter()
            .find(|r| r.occurrence_uri == occurrence_uri && r.dwc_term == dwc_term)
            .map(|r| r.body.clone())
    };

    // Stage 2: Resolve taxonomy. A page often repeats a taxon, and the
    // taxonomy caches don't coalesce concurrent misses, so look each distinct
    // (name, taxon id, kingdom hint) up once — in parallel — and share the
    // result.
    let lookups: Vec<Option<TaxonLookup>> = rows
        .iter()
        .map(|row| {
            let identifications = identifications_by_uri
                .get(&row.uri)
                .map(Vec::as_slice)
                .unwrap_or_default();
            community_ids.get(&row.uri).map(|community_id| {
                let name = community_id.scientific_name.as_str();
                (
                    name,
                    lookup_taxon_id(community_id, identifications),
                    taxonomy_kingdom_hint(name, row.kingdom.as_deref(), identifications),
                )
            })
        })
        .collect();
    let unique_lookups: Vec<TaxonLookup> = lookups
        .iter()
        .flatten()
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let gbif_taxonomies = futures::future::join_all(unique_lookups.iter().map(
        |(name, picked_id, kingdom)| async move {
            let picked = match picked_id {
                Some(id) => taxonomy.get_by_id(id).await.unwrap_or(None),
                None => None,
            };
            // The checklist is the source of truth for vernacular names, so
            // always try it first. The Moka caches fronting the clients keep
            // repeat lookups cheap.
            let detail = match picked {
                Some(detail) => Some(detail),
                None => taxonomy.get_by_name(name, *kingdom).await.unwrap_or(None),
            };
            detail.map(EffectiveTaxonomy::from)
        },
    ))
    .await;
    let gbif_taxonomies: HashMap<TaxonLookup, Option<EffectiveTaxonomy>> =
        unique_lookups.into_iter().zip(gbif_taxonomies).collect();

    // Stage 3: Build responses (pure data assembly, no I/O)
    let mut results = Vec::with_capacity(rows.len());

    for (row, lookup) in rows.iter().zip(&lookups) {
        let identifications = identifications_by_uri
            .get(&row.uri)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let identification_count = identifications.len() as i64;

        let community_id = community_ids
            .get(&row.uri)
            .map(|community_id| community_id.scientific_name.clone());
        let effective_taxonomy = lookup.as_ref().map(|lookup| {
            effective_taxonomy(
                lookup.0,
                gbif_taxonomies.get(lookup).and_then(Option::as_ref),
                identifications,
            )
        });

        let images = extract_images(row);

        let quality_issues = observing_db::quality::compute_issues(row, community_id.is_some());

        results.push(OccurrenceResponse {
            uri: row.uri.clone(),
            cid: row.cid.clone(),
            observer: profile_summary(&row.did, &profiles),
            community_id,
            effective_taxonomy,
            identification_count,
            // Raw Darwin Core eventDate string (date, date-time, or interval),
            // passed through verbatim for display.
            event_date: row.event_date.clone(),
            // Coordinates come from ST_X/ST_Y(location) — both are NULL
            // together when the column is NULL, so checking one suffices.
            location: match (row.latitude, row.longitude) {
                (Some(latitude), Some(longitude)) => Some(LocationResponse {
                    latitude,
                    longitude,
                    uncertainty_meters: row.coordinate_uncertainty_meters,
                }),
                _ => None,
            },
            organism_quantity: row.organism_quantity.clone(),
            organism_quantity_type: row.organism_quantity_type.clone(),
            occurrence_remarks: remark_body(&row.uri, observing_db::remarks::OCCURRENCE_REMARKS),
            event_remarks: remark_body(&row.uri, observing_db::remarks::EVENT_REMARKS),
            images,
            external_records: row
                .external_record_entries()
                .into_iter()
                .map(|entry| ExternalRecord {
                    uri: entry.uri,
                    service: entry.service,
                })
                .collect(),
            created_at: row.created_at.to_rfc3339(),
            like_count: Some(*like_counts.get(&row.uri).unwrap_or(&0)),
            viewer_has_liked: viewer_did.map(|_| viewer_likes.contains(&row.uri)),
            quality_issues,
        });
    }

    results
}

/// What an occurrence's taxonomy lookup depends on: its community ID name,
/// the taxon id (`gbif:NNN` / `col:ID`) to look up first (see
/// [`lookup_taxon_id`]), and the kingdom hint for a lookup by name.
type TaxonLookup<'a> = (&'a str, Option<String>, Option<&'a str>);

/// The taxon id to look an occurrence's community ID up by, ahead of its
/// name: the key `observing-resolve-taxa` gave it, else one an
/// identification of the name picked.
///
/// The resolver's key is what taxon pages and the explore filters already
/// file the occurrence under, so the lineage shown agrees with them. It
/// also covers IDs the name lookup can't: a homonym with no kingdom, keyed
/// from an iNaturalist taxonID through Wikidata ("Anisoptera" with
/// `inaturalist.org/taxa/47927`).
fn lookup_taxon_id(
    community_id: &CommunityId,
    identifications: &[IdentificationRow],
) -> Option<String> {
    community_id
        .accepted_taxon_key
        .clone()
        .or_else(|| picked_taxon_id(&community_id.scientific_name, identifications))
}

/// Kingdom hint for the checklist lookup of an occurrence's community ID.
///
/// The checklist can't tell homonyms apart without a kingdom ("Anisoptera"
/// is both the dragonfly suborder and a genus of dipterocarp trees). Taken,
/// in order, from:
///
/// 1. an identification of the community ID's own name;
/// 2. the occurrence row;
/// 3. the other identifications, but only when every one that names a
///    kingdom names the same one.
///
/// Other identifications can disagree with the community ID down to the
/// kingdom: one dragonfly observation also carries a "Tracheophyta" ID for
/// the plant it's perched on, and taking that kingdom filed "Anisoptera"
/// under the trees. With no agreed kingdom there's no hint, and a homonym
/// stays unresolved rather than resolving to the wrong taxon.
fn taxonomy_kingdom_hint<'a>(
    effective_name: &str,
    occurrence_kingdom: Option<&'a str>,
    identifications: &'a [IdentificationRow],
) -> Option<&'a str> {
    let of_name = identifications
        .iter()
        .filter(|id| id.scientific_name == effective_name)
        .find_map(|id| id.kingdom.as_deref());
    of_name.or(occurrence_kingdom).or_else(|| {
        let mut kingdoms = identifications
            .iter()
            .filter_map(|id| id.kingdom.as_deref());
        let first = kingdoms.next()?;
        kingdoms.all(|k| k == first).then_some(first)
    })
}

/// Taxon id (`gbif:NNN` / `col:ID`) named by an identification of the
/// winning name, if any.
///
/// An identification's GBIF or COL taxonID names the exact usage, which a
/// name lookup can't recover for homonyms (e.g. "Anisoptera"), so it's
/// resolved by that id first.
fn picked_taxon_id(effective_name: &str, identifications: &[IdentificationRow]) -> Option<String> {
    identifications
        .iter()
        .filter(|id| id.scientific_name == effective_name)
        .find_map(|id| match taxon_uri::parse(id.taxon_id.as_deref()?) {
            TaxonRef::Gbif(key) => Some(format!("gbif:{key}")),
            TaxonRef::Col(id) => Some(format!("col:{id}")),
            _ => None,
        })
}

impl From<TaxonDetail> for EffectiveTaxonomy {
    fn from(detail: TaxonDetail) -> Self {
        EffectiveTaxonomy {
            scientific_name: detail.scientific_name,
            taxon_id: detail.taxon_id,
            vernacular_name: detail.common_name,
            rank: Some(detail.rank.to_lowercase()),
            kingdom: detail.kingdom,
            phylum: detail.phylum,
            class: detail.class,
            order: detail.order,
            family: detail.family,
            genus: detail.genus,
        }
    }
}

/// Build the effective taxonomy for a community ID, preferring its GBIF
/// lookup (`None` when GBIF had nothing or was unavailable).
fn effective_taxonomy(
    effective_name: &str,
    gbif: Option<&EffectiveTaxonomy>,
    identifications: &[IdentificationRow],
) -> EffectiveTaxonomy {
    if let Some(taxonomy) = gbif {
        return taxonomy.clone();
    }

    // GBIF unavailable — fall back to whatever taxonomy a matching identification has.
    if let Some(id) = identifications
        .iter()
        .find(|id| id.scientific_name == effective_name && id.kingdom.is_some())
    {
        return EffectiveTaxonomy {
            scientific_name: id.scientific_name.clone(),
            taxon_id: id.taxon_id.clone(),
            vernacular_name: None,
            rank: id.taxon_rank.as_deref().map(str::to_lowercase),
            kingdom: id.kingdom.clone(),
            phylum: id.phylum.clone(),
            class: id.class.clone(),
            order: id.order_.clone(),
            family: id.family.clone(),
            genus: id.genus.clone(),
        };
    }

    // Bare minimum: just the name
    EffectiveTaxonomy {
        scientific_name: effective_name.to_string(),
        taxon_id: None,
        vernacular_name: None,
        rank: None,
        kingdom: None,
        phylum: None,
        class: None,
        order: None,
        family: None,
        genus: None,
    }
}

/// Generic helper: resolve profiles for a slice of rows and map each into an enriched type.
async fn enrich_rows<R, E>(
    resolver: &IdentityResolver,
    rows: &[R],
    get_did: impl Fn(&R) -> &str,
    build: impl Fn(&R, ProfileSummary) -> E,
) -> Vec<E> {
    let dids: Vec<String> = rows.iter().map(|r| get_did(r).to_string()).collect();
    let profiles = resolver.get_profiles(&dids).await;
    rows.iter()
        .map(|row| build(row, profile_summary(get_did(row), &profiles)))
        .collect()
}

/// Enrich identifications with profile info and what has changed on their
/// occurrences since
pub async fn enrich_identifications(
    pool: &PgPool,
    resolver: &IdentityResolver,
    rows: &[IdentificationRow],
) -> Vec<EnrichedIdentification> {
    let uris: Vec<String> = rows.iter().map(|r| r.uri.clone()).collect();
    let changes = occurrence_versions::changes_since_identifications(pool, &uris)
        .await
        .unwrap_or_else(|e| {
            warn!(error = %e, "Failed to load changes since identifications");
            HashMap::new()
        });
    enrich_rows(
        resolver,
        rows,
        |r| &r.did,
        |row, profile| EnrichedIdentification {
            identifier: profile,
            changed_since_id: changes.get(&row.uri).cloned(),
            row: row.clone(),
        },
    )
    .await
}

/// Enrich comments with profile info
pub async fn enrich_comments(
    resolver: &IdentityResolver,
    rows: &[CommentRow],
) -> Vec<EnrichedComment> {
    enrich_rows(
        resolver,
        rows,
        |r| &r.did,
        |row, profile| EnrichedComment {
            commenter: profile,
            row: row.clone(),
        },
    )
    .await
}

/// Enrich interactions with profile info
pub async fn enrich_interactions(
    resolver: &IdentityResolver,
    rows: &[InteractionRow],
) -> Vec<EnrichedInteraction> {
    enrich_rows(
        resolver,
        rows,
        |r| &r.did,
        |row, profile| EnrichedInteraction {
            creator: profile,
            row: row.clone(),
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use observing_db::types::{BlobEntry, BlobImage, BlobRef};

    fn make_row(media: Option<serde_json::Value>) -> OccurrenceRow {
        OccurrenceRow {
            uri: "at://did:plc:test/bio.lexicons.temp.v0-1.occurrence/1".into(),
            cid: "cid".into(),
            did: "did:plc:test".into(),
            scientific_name: None,
            event_date: Some("2024-06-15".into()),
            latitude: Some(0.0),
            longitude: Some(0.0),
            coordinate_uncertainty_meters: None,
            associated_media: media,
            external_records: None,
            recorded_by: None,
            taxon_id: None,
            taxon_rank: None,
            kingdom: None,
            phylum: None,
            class: None,
            order_: None,
            family: None,
            genus: None,
            organism_quantity: None,
            organism_quantity_type: None,
            created_at: Utc::now(),
            distance_meters: None,
            source: None,
        }
    }

    fn blob_entry(cid: &str, mime: &str, ref_style: &str) -> BlobEntry {
        blob_entry_with_license(cid, mime, ref_style, None)
    }

    fn blob_entry_with_license(
        cid: &str,
        mime: &str,
        ref_style: &str,
        license: Option<&str>,
    ) -> BlobEntry {
        let ref_ = match ref_style {
            "link" => BlobRef::Link {
                link: cid.to_string(),
            },
            _ => BlobRef::Bare(cid.to_string()),
        };
        BlobEntry {
            image: BlobImage {
                ref_,
                mime_type: mime.to_string(),
            },
            alt: None,
            license: license.map(str::to_string),
            media_uri: None,
        }
    }

    fn blobs_to_json(entries: Vec<BlobEntry>) -> serde_json::Value {
        serde_json::to_value(entries).unwrap()
    }

    #[test]
    fn test_extract_images_no_media() {
        let row = make_row(None);
        assert!(extract_images(&row).is_empty());
    }

    #[test]
    fn test_extract_images_non_array() {
        let row = make_row(Some(serde_json::json!("not an array")));
        assert!(extract_images(&row).is_empty());
    }

    #[test]
    fn test_extract_images_empty_array() {
        let row = make_row(Some(blobs_to_json(vec![])));
        assert!(extract_images(&row).is_empty());
    }

    #[test]
    fn test_extract_images_with_link() {
        let row = make_row(Some(blobs_to_json(vec![blob_entry(
            "bafkreiabc123",
            "image/jpeg",
            "link",
        )])));
        let images = extract_images(&row);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].url, "/media/blob/did:plc:test/bafkreiabc123");
        assert!(images[0].license.is_none());
    }

    #[test]
    fn test_extract_images_with_string_ref() {
        let row = make_row(Some(blobs_to_json(vec![blob_entry(
            "bafkreixyz789",
            "image/jpeg",
            "bare",
        )])));
        let images = extract_images(&row);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].url, "/media/blob/did:plc:test/bafkreixyz789");
    }

    #[test]
    fn test_extract_images_multiple() {
        let row = make_row(Some(blobs_to_json(vec![
            blob_entry("cid1", "image/jpeg", "link"),
            blob_entry("cid2", "image/png", "link"),
        ])));
        let images = extract_images(&row);
        assert_eq!(images.len(), 2);
        let urls: Vec<&str> = images.iter().map(|i| i.url.as_str()).collect();
        assert!(urls.contains(&"/media/blob/did:plc:test/cid1"));
        assert!(urls.contains(&"/media/blob/did:plc:test/cid2"));
    }

    #[test]
    fn test_extract_images_passes_through_license() {
        let row = make_row(Some(blobs_to_json(vec![blob_entry_with_license(
            "cidlic",
            "image/jpeg",
            "link",
            Some("https://creativecommons.org/licenses/by/4.0/"),
        )])));
        let images = extract_images(&row);
        assert_eq!(images.len(), 1);
        assert_eq!(
            images[0].license.as_deref(),
            Some("https://creativecommons.org/licenses/by/4.0/")
        );
    }

    #[test]
    fn test_extract_images_upgrades_legacy_spdx_license() {
        // Media records written before lexicons.bio#35 still hold SPDX
        // identifiers in their author's PDS; clients only ever see the URI.
        let row = make_row(Some(blobs_to_json(vec![blob_entry_with_license(
            "cidlic",
            "image/jpeg",
            "link",
            Some("CC-BY-NC-SA-4.0"),
        )])));
        let images = extract_images(&row);
        assert_eq!(
            images[0].license.as_deref(),
            Some("https://creativecommons.org/licenses/by-nc-sa/4.0/")
        );
    }

    #[test]
    fn test_extract_images_passes_through_unrecognized_license() {
        let row = make_row(Some(blobs_to_json(vec![blob_entry_with_license(
            "cidlic",
            "image/jpeg",
            "link",
            Some("All rights reserved"),
        )])));
        let images = extract_images(&row);
        assert_eq!(images[0].license.as_deref(), Some("All rights reserved"));
    }

    #[test]
    fn test_extract_images_missing_image_field() {
        // Invalid blob entries that can't deserialize just get skipped by blob_entries()
        let row = make_row(Some(serde_json::json!([
            {"notImage": {"ref": {"$link": "cid1"}}}
        ])));
        assert!(extract_images(&row).is_empty());
    }

    #[test]
    fn test_extract_images_missing_ref_field() {
        let row = make_row(Some(serde_json::json!([
            {"image": {"mimeType": "image/jpeg"}}
        ])));
        assert!(extract_images(&row).is_empty());
    }

    #[test]
    fn test_blob_entry_roundtrip_link_format() {
        let json_str =
            r#"{"image":{"ref":{"$link":"bafkreiabc123"},"mimeType":"image/jpeg"},"alt":""}"#;
        let entry: BlobEntry = serde_json::from_str(json_str).unwrap();
        assert_eq!(entry.image.ref_.cid(), "bafkreiabc123");
        assert_eq!(entry.image.mime_type, "image/jpeg");
    }

    #[test]
    fn test_blob_entry_roundtrip_bare_format() {
        let json_str = r#"{"image":{"ref":"bafkreixyz789","mimeType":"image/jpeg"}}"#;
        let entry: BlobEntry = serde_json::from_str(json_str).unwrap();
        assert_eq!(entry.image.ref_.cid(), "bafkreixyz789");
    }

    #[test]
    fn test_profile_summary_found() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "did:plc:alice".to_string(),
            Arc::new(Profile {
                did: "did:plc:alice".to_string(),
                handle: "alice.bsky.social".to_string(),
                display_name: Some("Alice".to_string()),
                avatar: Some("https://cdn.example.com/avatar.jpg".to_string()),
            }),
        );
        let summary = profile_summary("did:plc:alice", &profiles);
        assert_eq!(summary.did, "did:plc:alice");
        assert_eq!(summary.handle.as_deref(), Some("alice.bsky.social"));
        assert_eq!(summary.display_name.as_deref(), Some("Alice"));
        assert!(summary.avatar.is_some());
    }

    #[test]
    fn test_profile_summary_not_found() {
        let profiles = HashMap::new();
        let summary = profile_summary("did:plc:unknown", &profiles);
        assert_eq!(summary.did, "did:plc:unknown");
        assert!(summary.handle.is_none());
        assert!(summary.display_name.is_none());
        assert!(summary.avatar.is_none());
    }

    fn ident(name: &str, kingdom: Option<&str>) -> IdentificationRow {
        IdentificationRow {
            uri: format!("at://did:plc:test/bio.lexicons.temp.v0-1.identification/{name}"),
            cid: "cid".into(),
            did: "did:plc:test".into(),
            subject_uri: "at://did:plc:test/bio.lexicons.temp.v0-1.occurrence/1".into(),
            subject_cid: "cid".into(),
            scientific_name: name.into(),
            taxon_rank: None,
            identification_qualifier: None,
            taxon_id: None,
            identification_verification_status: None,
            type_status: None,
            date_identified: Utc::now(),
            kingdom: kingdom.map(str::to_string),
            phylum: None,
            class: None,
            order_: None,
            family: None,
            genus: None,
        }
    }

    #[test]
    fn kingdom_hint_ignores_a_disagreeing_id_in_another_kingdom() {
        // The newest ID is the plant the dragonfly is perched on; the
        // community ID's own identification says Animalia.
        let ids = [
            ident("Tracheophyta", Some("Plantae")),
            ident("Anisoptera", Some("Animalia")),
            ident("Celithemis martha", Some("Animalia")),
        ];
        assert_eq!(
            taxonomy_kingdom_hint("Anisoptera", None, &ids),
            Some("Animalia")
        );
    }

    #[test]
    fn kingdom_hint_prefers_the_community_id_over_the_occurrence() {
        let ids = [ident("Anisoptera", Some("Animalia"))];
        assert_eq!(
            taxonomy_kingdom_hint("Anisoptera", Some("Plantae"), &ids),
            Some("Animalia")
        );
    }

    #[test]
    fn kingdom_hint_falls_back_to_the_occurrence() {
        let ids = [ident("Anisoptera", None), ident("Quercus", Some("Plantae"))];
        assert_eq!(
            taxonomy_kingdom_hint("Anisoptera", Some("Animalia"), &ids),
            Some("Animalia")
        );
    }

    #[test]
    fn kingdom_hint_takes_other_ids_only_when_they_agree() {
        let agree = [
            ident("Anisoptera", None),
            ident("Celithemis martha", Some("Animalia")),
            ident("Libellulidae", Some("Animalia")),
        ];
        assert_eq!(
            taxonomy_kingdom_hint("Anisoptera", None, &agree),
            Some("Animalia")
        );

        let disagree = [
            ident("Anisoptera", None),
            ident("Tracheophyta", Some("Plantae")),
            ident("Celithemis martha", Some("Animalia")),
        ];
        assert_eq!(taxonomy_kingdom_hint("Anisoptera", None, &disagree), None);
    }

    fn community_id(name: &str, key: Option<&str>) -> CommunityId {
        CommunityId {
            scientific_name: name.into(),
            accepted_taxon_key: key.map(str::to_string),
        }
    }

    #[test]
    fn lookup_taxon_id_prefers_the_resolved_key() {
        let mut picked = ident("Anisoptera", None);
        picked.taxon_id = Some("https://www.catalogueoflife.org/data/taxon/WFZ".into());
        assert_eq!(
            lookup_taxon_id(&community_id("Anisoptera", Some("col:9WLT3")), &[picked]),
            Some("col:9WLT3".into())
        );
    }

    #[test]
    fn lookup_taxon_id_falls_back_to_a_picked_taxon_id() {
        let mut picked = ident("Anisoptera", None);
        picked.taxon_id = Some("https://www.catalogueoflife.org/data/taxon/9WLT3".into());
        assert_eq!(
            lookup_taxon_id(&community_id("Anisoptera", None), &[picked]),
            Some("col:9WLT3".into())
        );
        // An iNaturalist taxonID isn't one the checklist can look up.
        let mut inat = ident("Anisoptera", None);
        inat.taxon_id = Some("https://www.inaturalist.org/taxa/47927".into());
        assert_eq!(
            lookup_taxon_id(&community_id("Anisoptera", None), &[inat]),
            None
        );
    }
}
