use crate::quality::QualitySelection;
use crate::taxon_key::TaxonKey;
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use ts_rs::TS;
use utoipa::ToSchema;

/// A single blob/image entry as stored in the `associated_media` JSONB column.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobEntry {
    pub image: BlobImage,
    #[serde(default)]
    pub alt: Option<String>,
    /// SPDX license identifier mirrored from the media record (e.g. `CC-BY-4.0`).
    #[serde(default)]
    pub license: Option<String>,
    /// AT URI of the `bio.lexicons.temp.v0-1.media` record this entry was
    /// resolved from, which is how an edit matches a photo to the occurrence's
    /// media strong ref. Absent on rows indexed before it was recorded, and
    /// on legacy inline `blobs`, which have no media record.
    #[serde(default, rename = "mediaUri", skip_serializing_if = "Option::is_none")]
    pub media_uri: Option<String>,
}

/// Image metadata within a blob entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobImage {
    #[serde(rename = "ref")]
    pub ref_: BlobRef,
    pub mime_type: String,
}

/// The CID reference for a blob, supporting both `{"$link": "cid"}` and `"cid"` formats.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BlobRef {
    Link {
        #[serde(rename = "$link")]
        link: String,
    },
    Bare(String),
}

impl BlobRef {
    /// Extract the CID string regardless of format.
    pub fn cid(&self) -> &str {
        match self {
            BlobRef::Link { link } => link,
            BlobRef::Bare(s) => s,
        }
    }
}

/// A single entry of the occurrence lexicon's `externalRecords` array, as
/// stored in the `external_records` JSONB column: the same occurrence held in
/// another AT Protocol lexicon or on an off-network service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalRecordEntry {
    /// Stable URI of the record on the holding service. Any scheme, including
    /// `at://` for records kept in another AT Protocol lexicon.
    pub uri: String,
    /// Short identifier for the holding service (`inaturalist`, `bugguide`, an
    /// AT Protocol app name, ...). The lexicon's known values are explicitly
    /// not exhaustive, so this stays free text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[ts(export, export_to = "bindings/")]
pub enum InteractionDirection {
    AtoB,
    BtoA,
    #[serde(rename = "bidirectional")]
    Bidirectional,
}

/// Occurrence row returned from SELECT queries
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct OccurrenceRow {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub scientific_name: Option<String>,
    /// The verbatim Darwin Core `eventDate` string — a single date, date-time,
    /// or interval (e.g. `1971`, `1995-05-21/1995-05-23`). Surfaced as-is for
    /// display; selected aliased from the `event_date_raw` column. The derived
    /// `[start, end)` instants live in the `event_date_start`/`event_date_end`
    /// columns, used only by feed ordering/filters (not read back into this
    /// struct).
    /// NULL on survey-based occurrences whose `eventDate` lives on a referenced
    /// `bio.lexicons.temp.v0-1.survey` record we don't yet ingest.
    pub event_date: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub coordinate_uncertainty_meters: Option<i32>,
    pub associated_media: Option<serde_json::Value>,
    /// Raw `externalRecords` array from the record (see
    /// [`ExternalRecordEntry`]). NULL both on records without external
    /// references and on rows ingested before the column existed.
    pub external_records: Option<serde_json::Value>,
    pub recorded_by: Option<String>,
    pub taxon_id: Option<String>,
    pub taxon_rank: Option<String>,
    pub kingdom: Option<String>,
    pub phylum: Option<String>,
    pub class: Option<String>,
    #[sqlx(rename = "order")]
    #[serde(rename = "order")]
    pub order_: Option<String>,
    pub family: Option<String>,
    pub genus: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Darwin Core dwc:organismQuantity (free text). Only selected by the
    /// single-occurrence and feed queries that include the shared
    /// `occurrence_columns!` set; defaults to None elsewhere.
    #[sqlx(default)]
    pub organism_quantity: Option<String>,
    /// Darwin Core dwc:organismQuantityType (open vocabulary). See
    /// `organism_quantity`.
    #[sqlx(default)]
    pub organism_quantity_type: Option<String>,
    /// Only present in nearby queries
    #[sqlx(default)]
    pub distance_meters: Option<f64>,
    /// Only present in home feed queries
    #[sqlx(default)]
    pub source: Option<String>,
}

impl OccurrenceRow {
    /// Parse `associated_media` JSONB into typed blob entries.
    /// Returns an empty vec if the field is `None` or cannot be deserialized.
    pub fn blob_entries(&self) -> Vec<BlobEntry> {
        self.associated_media
            .as_ref()
            .and_then(|v| Vec::<BlobEntry>::deserialize(v).ok())
            .unwrap_or_default()
    }

    /// Parse `external_records` JSONB into typed entries.
    /// Returns an empty vec if the field is `None` or cannot be deserialized.
    pub fn external_record_entries(&self) -> Vec<ExternalRecordEntry> {
        self.external_records
            .as_ref()
            .and_then(|v| Vec::<ExternalRecordEntry>::deserialize(v).ok())
            .unwrap_or_default()
    }
}

/// Identification row returned from SELECT queries
#[derive(Debug, Clone, Serialize, Deserialize, FromRow, TS, ToSchema)]
pub struct IdentificationRow {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_uri: String,
    pub subject_cid: String,
    pub scientific_name: String,
    #[ts(optional)]
    pub taxon_rank: Option<String>,
    #[ts(optional)]
    pub identification_qualifier: Option<String>,
    #[ts(optional)]
    pub taxon_id: Option<String>,
    #[ts(optional)]
    pub identification_verification_status: Option<String>,
    #[ts(optional)]
    pub type_status: Option<String>,
    pub date_identified: DateTime<Utc>,
    // Darwin Core taxonomy
    #[ts(optional)]
    pub kingdom: Option<String>,
    #[ts(optional)]
    pub phylum: Option<String>,
    #[ts(optional)]
    pub class: Option<String>,
    #[sqlx(rename = "order")]
    #[serde(rename = "order")]
    #[ts(optional)]
    pub order_: Option<String>,
    #[ts(optional)]
    pub family: Option<String>,
    #[ts(optional)]
    pub genus: Option<String>,
}

/// Comment row returned from SELECT queries
#[derive(Debug, Clone, Serialize, Deserialize, FromRow, TS, ToSchema)]
pub struct CommentRow {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_uri: String,
    pub subject_cid: String,
    pub body: String,
    #[ts(optional)]
    pub reply_to_uri: Option<String>,
    #[ts(optional)]
    pub reply_to_cid: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Like row
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct LikeRow {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_uri: String,
    pub subject_cid: String,
    pub created_at: NaiveDateTime,
}

/// Interaction row returned from SELECT queries
#[derive(Debug, Clone, Serialize, Deserialize, FromRow, TS, ToSchema)]
pub struct InteractionRow {
    pub uri: String,
    pub cid: String,
    pub did: String,
    // Subject A
    #[ts(optional)]
    pub subject_a_occurrence_uri: Option<String>,
    #[ts(optional)]
    pub subject_a_taxon_name: Option<String>,
    #[ts(optional)]
    pub subject_a_kingdom: Option<String>,
    // Subject B
    #[ts(optional)]
    pub subject_b_occurrence_uri: Option<String>,
    #[ts(optional)]
    pub subject_b_taxon_name: Option<String>,
    #[ts(optional)]
    pub subject_b_kingdom: Option<String>,
    // Interaction details
    pub interaction_type: String,
    #[ts(as = "InteractionDirection")]
    #[schema(value_type = InteractionDirection)]
    pub direction: String,
    #[ts(optional)]
    pub comment: Option<String>,
    pub created_at: DateTime<Utc>,
    #[ts(optional)]
    pub indexed_at: Option<DateTime<Utc>>,
}

/// Community ID row from the materialized view
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct CommunityIdRow {
    pub occurrence_uri: String,
    pub scientific_name: String,
    pub kingdom: Option<String>,
    pub id_count: i64,
}

/// Private location data row
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct OccurrencePrivateDataRow {
    pub exact_latitude: f64,
    pub exact_longitude: f64,
    pub geoprivacy: String,
    pub effective_geoprivacy: Option<String>,
}

/// Per-user appview preferences row
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct UserPreferencesRow {
    pub did: String,
    pub default_license: Option<String>,
    pub basemap: Option<String>,
    pub crosspost_inaturalist: Option<bool>,
    pub crosspost_inaturalist_require_photos: Option<bool>,
    pub scientific_name_first: Option<bool>,
    pub updated_at: DateTime<Utc>,
}

/// An account on another platform that a user has linked for cross-posting.
/// Not `Serialize`: `access_token` must never reach a response or a log.
#[derive(Debug, Clone, FromRow)]
pub struct LinkedAccountRow {
    pub did: String,
    pub service: String,
    pub external_user_id: String,
    pub external_login: String,
    pub access_token: String,
    pub linked_at: DateTime<Utc>,
}

/// One occurrence queued for, or posted to, another platform.
#[derive(Debug, Clone, FromRow)]
pub struct CrosspostRow {
    pub occurrence_uri: String,
    pub service: String,
    pub did: String,
    /// Permalink of the record on the other platform, once it exists there.
    pub external_uri: Option<String>,
    pub synced_blob_cids: Vec<String>,
    /// `pending`, `synced`, or `failed`.
    pub status: String,
    pub attempts: i32,
    pub last_error: Option<String>,
    /// Records the ingester must index before this crosspost may run.
    pub awaits_uris: Vec<String>,
    /// Times it has found the ingester not done yet.
    pub waits: i32,
}

/// A link cross-posting produced: an `externalRecords` entry that is ours.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct CrosspostLink {
    pub service: String,
    pub external_uri: String,
}

/// Parameters for upserting an occurrence.
///
/// `event_date`, `longitude`, and `latitude` are optional because the
/// underlying lexicon (bio.lexicons.temp.v0-1.occurrence) lists them as
/// optional. Survey-based records carry these on a separate
/// bio.lexicons.temp.v0-1.survey record referenced by `eventID`. Read
/// queries in the appview filter incomplete rows out so callers still
/// see fully-populated occurrences.
#[derive(Debug, Clone)]
pub struct UpsertOccurrenceParams {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub scientific_name: Option<String>,
    /// Start of the half-open `[start, end)` interval `event_date_raw` denotes:
    /// the value feeds sort by. NULL when the raw value is absent or not a
    /// recognized date/interval.
    pub event_date_start: Option<DateTime<Utc>>,
    /// Exclusive end of that interval (e.g. `1971` → `1972-01-01`). Set together
    /// with `event_date_start`; date-overlap filters compare against both.
    pub event_date_end: Option<DateTime<Utc>>,
    /// Verbatim Darwin Core `eventDate` (date, date-time, or interval), kept
    /// for display and round-tripping. May be present even when the bounds are
    /// NULL (an unparseable but non-empty value).
    pub event_date_raw: Option<String>,
    pub longitude: Option<f64>,
    pub latitude: Option<f64>,
    pub coordinate_uncertainty_meters: Option<i32>,
    /// Darwin Core dwc:organismQuantity — free text (an int/float, or
    /// categorical like "many"/"10-100").
    pub organism_quantity: Option<String>,
    /// Darwin Core dwc:organismQuantityType — open vocabulary
    /// ("individuals", "percent-cover", ...).
    pub organism_quantity_type: Option<String>,
    pub associated_media: OccurrenceMedia,
    /// AT URIs of the media records the record references, resolved or not.
    pub media_uris: Vec<String>,
    /// The record's `externalRecords` array serialized verbatim (see
    /// [`ExternalRecordEntry`]). None when the record carries no entries.
    pub external_records: Option<serde_json::Value>,
    /// The record's `occurrenceRemarksID`: AT-URI of the
    /// `bio.lexicons.temp.v0-1.remark` whose body fills dwc:occurrenceRemarks.
    pub occurrence_remarks_uri: Option<String>,
    /// The record's `eventRemarksID`, filling dwc:eventRemarks.
    pub event_remarks_uri: Option<String>,
    pub recorded_by: Option<String>,
    pub taxon_id: Option<String>,
    pub taxon_rank: Option<String>,
    pub kingdom: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// What an occurrence upsert writes to `associated_media`.
///
/// "The record has no media" and "the record's media couldn't be resolved"
/// both leave nothing to store, but must not be conflated: the first clears
/// the column (an edit that removes every photo, #1083), the second keeps it
/// (a transient PDS failure must not wipe photos already resolved).
#[derive(Debug, Clone, PartialEq)]
pub enum OccurrenceMedia {
    /// The record carries no media; the column is cleared.
    None,
    /// Blob entries (a JSON array of [`BlobEntry`]) resolved from the
    /// record's media refs, to store.
    Entries(serde_json::Value),
    /// The record references media that hasn't been resolved — the ingester
    /// couldn't fetch any of it, or the caller doesn't resolve refs at all.
    /// An existing row keeps its stored value; a new row stores NULL.
    Unresolved,
}

impl OccurrenceMedia {
    /// The value bound for the column: NULL unless there are entries.
    pub fn entries(&self) -> Option<&serde_json::Value> {
        match self {
            OccurrenceMedia::Entries(v) => Some(v),
            OccurrenceMedia::None | OccurrenceMedia::Unresolved => None,
        }
    }
}

/// Parameters for upserting an identification
#[derive(Debug, Clone)]
pub struct UpsertIdentificationParams {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_uri: String,
    pub subject_cid: String,
    pub scientific_name: String,
    pub taxon_rank: Option<String>,
    pub taxon_id: Option<String>,
    pub date_identified: DateTime<Utc>,
    pub kingdom: Option<String>,
    /// Resolved key of the accepted taxon. Populated by the
    /// taxonomy resolver before the upsert; downstream queries
    /// (community_ids matview, taxon-page filters) join on this.
    pub accepted_taxon_key: Option<TaxonKey>,
}

/// Parameters for upserting a comment
#[derive(Debug, Clone)]
pub struct UpsertCommentParams {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_uri: String,
    pub subject_cid: String,
    pub body: String,
    pub reply_to_uri: Option<String>,
    pub reply_to_cid: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Parameters for upserting a `bio.lexicons.temp.v0-1.remark` record
#[derive(Debug, Clone)]
pub struct UpsertRemarkParams {
    pub uri: String,
    pub cid: String,
    pub did: String,
    /// The remark's self-declared subject. Not what attaches it — the subject
    /// record's forward reference does — but reads require the two to agree.
    pub subject_uri: String,
    /// Darwin Core term the remark fills (`occurrenceRemarks`, ...).
    pub dwc_term: String,
    pub body: String,
    pub license: Option<String>,
}

/// A remark resolved through an occurrence's forward reference: the text that
/// fills `dwc_term` on `occurrence_uri`.
#[derive(Debug, Clone, FromRow)]
pub struct ResolvedRemarkRow {
    pub occurrence_uri: String,
    pub uri: String,
    pub dwc_term: String,
    pub body: String,
    pub license: Option<String>,
}

/// Parameters for upserting an interaction
#[derive(Debug, Clone)]
pub struct UpsertInteractionParams {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_a_occurrence_uri: Option<String>,
    pub subject_a_occurrence_cid: Option<String>,
    pub subject_a_taxon_name: Option<String>,
    pub subject_a_kingdom: Option<String>,
    pub subject_b_occurrence_uri: Option<String>,
    pub subject_b_occurrence_cid: Option<String>,
    pub subject_b_taxon_name: Option<String>,
    pub subject_b_kingdom: Option<String>,
    pub interaction_type: String,
    pub direction: String,
    pub comment: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Parameters for creating a like
#[derive(Debug, Clone)]
pub struct CreateLikeParams {
    pub uri: String,
    pub cid: String,
    pub did: String,
    pub subject_uri: String,
    pub subject_cid: String,
    pub created_at: NaiveDateTime,
}

/// Options for explore feed queries
#[derive(Debug, Clone, Default)]
pub struct ExploreFeedOptions {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
    pub taxon: Option<String>,
    pub kingdom: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    /// Only occurrences recorded by this DID.
    pub observer: Option<String>,
    /// Data-quality criteria every returned row must meet. Empty applies no
    /// filter; see [`crate::quality::QualitySelection`].
    pub quality: QualitySelection,
}

/// Options for profile feed queries
#[derive(Debug, Clone, Default)]
pub struct ProfileFeedOptions {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
    pub feed_type: Option<ProfileFeedType>,
}

#[derive(Debug, Clone, Default)]
pub enum ProfileFeedType {
    Observations,
    Identifications,
    #[default]
    All,
}

/// Result of a profile feed query
#[derive(Debug, Clone)]
pub struct ProfileFeedResult {
    pub occurrences: Vec<OccurrenceRow>,
    pub identifications: Vec<IdentificationRow>,
    pub counts: ProfileCounts,
}

#[derive(Debug, Clone)]
pub struct ProfileCounts {
    pub observations: i64,
    pub identifications: i64,
    pub species: i64,
}

/// Options for home feed queries
#[derive(Debug, Clone, Default)]
pub struct HomeFeedOptions {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
    /// Data-quality criteria every returned row must meet. The home feed
    /// always requests `complete`; see [`crate::quality::QualitySelection`].
    pub quality: QualitySelection,
}

/// Options for taxon occurrence queries
#[derive(Debug, Clone, Default)]
pub struct TaxonOccurrenceOptions {
    pub limit: Option<i64>,
    pub cursor: Option<String>,
    pub kingdom: Option<String>,
}
