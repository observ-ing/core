//! Shared record processing: convert AT Protocol lexicon JSON → database params.
//!
//! This module is gated behind the `processing` feature flag and provides
//! conversion functions used by both the appview (synchronous path) and
//! the ingester (asynchronous firehose path).

use crate::types::{
    BlobEntry, CreateLikeParams, ExternalRecordEntry, OccurrenceMedia, UpsertCommentParams,
    UpsertIdentificationParams, UpsertInteractionParams, UpsertOccurrenceParams,
    UpsertRemarkParams,
};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use observing_lexicons::bio_lexicons::temp::v0_1::occurrence::Occurrence;
use observing_lexicons::bio_lexicons::temp::v0_1::remark::Remark;
use observing_lexicons::ing_observ::temp::{
    comment::Comment,
    interaction::{Interaction, InteractionSubject},
};
use serde::Deserialize;
use serde_json::Value;

/// Errors that can occur during record processing
#[derive(Debug)]
pub enum ProcessingError {
    /// JSON could not be deserialized into the expected lexicon type
    Deserialization(serde_json::Error),
    /// Required field is missing or invalid
    InvalidField(String),
}

impl std::fmt::Display for ProcessingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Deserialization(e) => write!(f, "deserialization error: {e}"),
            Self::InvalidField(msg) => write!(f, "invalid field: {msg}"),
        }
    }
}

impl std::error::Error for ProcessingError {}

/// Parse an ISO 8601 date string into a DateTime<Utc>
pub fn parse_datetime(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .ok()
}

/// Parse an ISO 8601 date string into a NaiveDateTime
pub fn parse_naive_datetime(s: &str) -> Option<NaiveDateTime> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.naive_utc())
        .ok()
}

/// A Darwin Core `eventDate` value normalized to the half-open `[start, end)`
/// UTC interval it denotes. A single value expands to the implicit interval of
/// its stated precision (`1971` → `[1971-01-01, 1972-01-01)`); an explicit
/// interval spans from the start of its first component to the end of its last.
///
/// `start` is what feeds sort by; `[start, end)` is what date filters overlap
/// against (see PR #2). The raw string is kept separately for display fidelity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventDateBounds {
    /// Earliest instant the value could refer to (inclusive).
    pub start: DateTime<Utc>,
    /// Latest instant the value could refer to (exclusive).
    pub end: DateTime<Utc>,
}

/// Expand a Darwin Core `eventDate` string into a half-open `[start, end)` UTC
/// interval, or `None` if it is not a recognized date / date-time / interval.
///
/// Parsing is delegated to the `edtf` crate, so the full EDTF (ISO 8601-2)
/// value space is accepted: ISO 8601-1 single dates and date-times, reduced
/// precision (`1971`, `1906-06`), unspecified digits (`196X` decade, `19XX`
/// century), uncertainty/approximation flags (`1984?`, `1984~`), and intervals
/// separated by a solidus (`1995-05-21/1995-05-23`). Every value is normalized
/// to the implicit interval its precision denotes — `1971` → `[1971-01-01,
/// 1972-01-01)`, `196X` → `[1960-01-01, 1970-01-01)`.
///
/// Returns `None` (raw string still preserved upstream for display) for inputs
/// with no finite, sortable bounds: open/unknown-terminal intervals (`2019/..`,
/// `/2019`), 5+ digit `Y`-years, and inverted intervals.
pub fn expand_event_date(s: &str) -> Option<EventDateBounds> {
    use edtf::level_1::Edtf;

    let s = s.trim();

    // Fast path for full RFC 3339 timestamps. The app writes `eventDate` via
    // `Date#toISOString()`, which includes fractional seconds (`...:00.000Z`) —
    // valid RFC 3339 but NOT valid EDTF, so the crate would reject it. Parse
    // these directly (also covers any offset) before falling back to EDTF.
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        let start = dt.with_timezone(&Utc);
        return Some(EventDateBounds {
            start,
            end: start + chrono::Duration::seconds(1),
        });
    }

    match Edtf::parse(s).ok()? {
        Edtf::DateTime(dt) => {
            // A complete instant; treat second precision as a 1-second interval.
            // `to_chrono` honors the value's offset (a naive time is read as UTC).
            let start = dt.to_chrono(&Utc);
            Some(EventDateBounds {
                start,
                end: start + chrono::Duration::seconds(1),
            })
        }
        Edtf::Date(date) => {
            let (start, end) = date_bounds(date)?;
            Some(EventDateBounds { start, end })
        }
        Edtf::Interval(from, to) => {
            // Span from the start of the first endpoint to the end of the last.
            let (start, _) = date_bounds(from)?;
            let (_, end) = date_bounds(to)?;
            (start < end).then_some(EventDateBounds { start, end })
        }
        Edtf::IntervalFrom(..) | Edtf::IntervalTo(..) | Edtf::YYear(_) => None,
    }
}

/// The half-open `[start, end)` UTC interval an EDTF date denotes, widened to
/// its stated precision. Uncertainty/approximation flags don't affect bounds.
fn date_bounds(date: edtf::level_1::Date) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    use edtf::level_1::{Precision, Season};

    match date.precision() {
        Precision::Day(y, m, d) => {
            let start = ymd(y, m, d)?;
            Some((start, start + chrono::Duration::days(1)))
        }
        // A specific or unspecified day within a known month.
        Precision::Month(y, m) | Precision::DayOfMonth(y, m) => {
            Some((ymd(y, m, 1)?, first_of_next_month(y, m)?))
        }
        // A known year with an unknown or unspecified month/day.
        Precision::Year(y) | Precision::MonthOfYear(y) | Precision::DayOfYear(y) => {
            Some((ymd(y, 1, 1)?, ymd(y.checked_add(1)?, 1, 1)?))
        }
        Precision::Decade(y) => Some((ymd(y, 1, 1)?, ymd(y.checked_add(10)?, 1, 1)?)),
        Precision::Century(y) => Some((ymd(y, 1, 1)?, ymd(y.checked_add(100)?, 1, 1)?)),
        // Meteorological quarters; Winter spans into the following year.
        Precision::Season(y, season) => match season {
            Season::Spring => Some((ymd(y, 3, 1)?, ymd(y, 6, 1)?)),
            Season::Summer => Some((ymd(y, 6, 1)?, ymd(y, 9, 1)?)),
            Season::Autumn => Some((ymd(y, 9, 1)?, ymd(y, 12, 1)?)),
            Season::Winter => Some((ymd(y, 12, 1)?, ymd(y.checked_add(1)?, 3, 1)?)),
        },
    }
}

/// Midnight UTC on the given calendar date, or `None` if it isn't a real date.
fn ymd(year: i32, month: u32, day: u32) -> Option<DateTime<Utc>> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).single()
}

/// First instant of the month after `year-month`, in UTC.
fn first_of_next_month(year: i32, month: u32) -> Option<DateTime<Utc>> {
    if month >= 12 {
        ymd(year.checked_add(1)?, 1, 1)
    } else {
        ymd(year, month + 1, 1)
    }
}

/// A strong reference to a `bio.lexicons.temp.v0-1.media` record, as it appears
/// in an occurrence's `media` array (legacy: `associatedMedia`). Callers (the
/// ingester) resolve these by fetching the referenced record from the author's
/// PDS to build `BlobEntry` values for `associated_media`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedMediaRef {
    pub uri: String,
    pub cid: String,
}

/// Result of parsing an occurrence record.
pub struct ParsedOccurrence {
    pub params: UpsertOccurrenceParams,
    /// Strong refs to `bio.lexicons.temp.v0-1.media` records. The ingester resolves
    /// these asynchronously to populate `params.associated_media`; the appview
    /// write path ignores this field because it already has the blobs in-memory.
    pub associated_media_refs: Vec<AssociatedMediaRef>,
}

/// Convert an occurrence record JSON to database params.
///
/// The `record_json` should be the full AT Protocol record value (a `serde_json::Value`).
/// Fields like `blobs` are extracted from the raw JSON to populate `associated_media`.
///
/// `fallback_time` is used for `created_at` when the record's `createdAt` is
/// missing or unparseable — typically the firehose commit time, which closely
/// tracks when the record was authored on the PDS. Using event_date as the
/// fallback would conflate post time with observation time and make backdated
/// observations sort to the wrong place in feeds.
///
pub fn occurrence_from_json(
    record_json: &Value,
    uri: String,
    cid: String,
    did: String,
    fallback_time: DateTime<Utc>,
) -> Result<ParsedOccurrence, ProcessingError> {
    let record_str = record_json.to_string();
    let record: Occurrence =
        serde_json::from_str(&record_str).map_err(ProcessingError::Deserialization)?;

    // Try flat coordinates first (bio.lexicons.temp.v0-1.occurrence), then fall back
    // to nested location object (legacy ing.observ.temp.occurrence records on PDS).
    let location = record_json.get("location");
    let lat = record
        .decimal_latitude
        .as_deref()
        .or_else(|| {
            location
                .and_then(|l| l.get("decimalLatitude"))
                .and_then(|v| v.as_str())
        })
        .and_then(|s| s.parse::<f64>().ok());
    let lng = record
        .decimal_longitude
        .as_deref()
        .or_else(|| {
            location
                .and_then(|l| l.get("decimalLongitude"))
                .and_then(|v| v.as_str())
        })
        .and_then(|s| s.parse::<f64>().ok());

    // Both coordinates must be present together to mean anything; mixing
    // one with NULL would silently misplace the point at the equator or
    // prime meridian.
    let coords = match (lat, lng) {
        (Some(lat), Some(lng)) => Some((lat, lng)),
        _ => None,
    };

    // The raw eventDate string is the source of truth for display and for
    // round-tripping ranges / reduced precision (e.g. "1971" or
    // "1995-05-21/1995-05-23"); `event_date` below is a sortable instant
    // derived from it. Fall back to the raw JSON key for legacy records.
    let event_date_raw = record
        .event_date
        .as_ref()
        .map(|d| d.to_string())
        .or_else(|| {
            record_json
                .get("eventDate")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .filter(|s| !s.trim().is_empty());

    // Half-open [start, end) bounds of the interval the eventDate denotes:
    // feeds sort by start, date filters overlap against both. NULL when the
    // value is absent or not a recognized date/interval — the raw string is
    // still preserved for display.
    let event_date_bounds = event_date_raw.as_deref().and_then(expand_event_date);
    let event_date_start = event_date_bounds.map(|b| b.start);
    let event_date_end = event_date_bounds.map(|b| b.end);

    // Extension fields: read from raw JSON (not part of bio.lexicons.temp.v0-1.occurrence schema)
    let created_at = record_json
        .get("createdAt")
        .and_then(|v| v.as_str())
        .and_then(parse_datetime)
        .unwrap_or(fallback_time);

    // The lexicon renamed `associatedMedia` → `media`; read the current key,
    // falling back to the legacy one for already-published records.
    let associated_media_refs: Vec<AssociatedMediaRef> = record_json
        .get("media")
        .or_else(|| record_json.get("associatedMedia"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let uri = v.get("uri").and_then(|u| u.as_str())?.to_string();
                    let cid = v.get("cid").and_then(|c| c.as_str())?.to_string();
                    Some(AssociatedMediaRef { uri, cid })
                })
                .collect()
        })
        .unwrap_or_default();

    // Legacy inline `blobs` (image embeds) are stored as-is. `media` strong
    // refs need their media records fetched, which is the ingester's job:
    // until it does, they're `Unresolved`, so a caller that doesn't resolve
    // (backfill, replay) keeps the photos already stored. A record with
    // neither has no media, and an edit that removed every photo must clear
    // the stored ones (#1083).
    let legacy_blobs = record_json.get("blobs").filter(|v| {
        // Borrow-deserialize to validate shape without cloning the Value.
        Vec::<BlobEntry>::deserialize(*v).is_ok_and(|blobs| !blobs.is_empty())
    });
    let associated_media = match legacy_blobs {
        Some(v) => OccurrenceMedia::Entries(v.clone()),
        None if !associated_media_refs.is_empty() => OccurrenceMedia::Unresolved,
        None => OccurrenceMedia::None,
    };

    // Cross-platform references to the same occurrence (iNaturalist, another
    // AT Protocol lexicon, ...). Stored as JSONB in the record's own shape;
    // the appview hands them to the client as-is for display and does not
    // resolve or validate the targets.
    let external_records = record
        .external_records
        .as_ref()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| ExternalRecordEntry {
                    uri: entry.uri.as_str().to_string(),
                    service: entry.service.as_ref().map(|s| s.as_str().to_string()),
                })
                .collect::<Vec<_>>()
        })
        .filter(|entries| !entries.is_empty())
        .and_then(|entries| serde_json::to_value(entries).ok());

    Ok(ParsedOccurrence {
        params: UpsertOccurrenceParams {
            uri,
            cid,
            did,
            scientific_name: None,
            event_date_start,
            event_date_end,
            event_date_raw,
            longitude: coords.map(|(_, lng)| lng),
            latitude: coords.map(|(lat, _)| lat),
            coordinate_uncertainty_meters: record
                .coordinate_uncertainty_in_meters
                .or_else(|| {
                    location
                        .and_then(|l| l.get("coordinateUncertaintyInMeters"))
                        .and_then(|v| v.as_i64())
                })
                .map(|v| v as i32),
            organism_quantity: record.organism_quantity.map(|q| q.to_string()),
            organism_quantity_type: record
                .organism_quantity_type
                .as_ref()
                .map(|t| t.as_str().to_string()),
            associated_media,
            external_records,
            // Forward references to remark records. Stored as-is: the remark
            // may not have been ingested yet (the appview writes it first, but
            // arrival order isn't guaranteed), so resolution happens at read
            // time in `remarks::get_for_occurrences`. Read from raw JSON: the
            // lexicon's canonical casing is `…RemarksID`, which the generated
            // struct's camelCase `…RemarksId` would silently miss (as with
            // `taxonID` on identifications).
            occurrence_remarks_uri: json_str(record_json, "occurrenceRemarksID"),
            event_remarks_uri: json_str(record_json, "eventRemarksID"),
            recorded_by: None,
            taxon_id: None,
            taxon_rank: None,
            kingdom: None,
            created_at,
        },
        associated_media_refs,
    })
}

/// Convert an identification record JSON to database params.
///
/// Expects the flat `bio.lexicons.temp.v0-1.identification` format.
///
/// `fallback_time` is used when `createdAt` cannot be parsed from the record
/// (typically the firehose event time).
pub fn identification_from_json(
    record_json: &Value,
    uri: String,
    cid: String,
    did: String,
    fallback_time: DateTime<Utc>,
) -> Result<UpsertIdentificationParams, ProcessingError> {
    let scientific_name = record_json
        .get("scientificName")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ProcessingError::InvalidField("missing scientificName".into()))?
        .to_string();

    let occurrence = record_json
        .get("occurrence")
        .ok_or_else(|| ProcessingError::InvalidField("missing occurrence reference".into()))?;
    let subject_uri = occurrence
        .get("uri")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ProcessingError::InvalidField("missing occurrence uri".into()))?
        .to_string();
    let subject_cid = occurrence
        .get("cid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ProcessingError::InvalidField("missing occurrence cid".into()))?
        .to_string();

    let taxon_rank = record_json
        .get("taxonRank")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let kingdom = record_json
        .get("kingdom")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // Darwin Core canonical casing is `taxonID` (uppercase ID); camelCasing it
    // would silently drop the field. See the identification lexicon on lexicons.bio.
    let taxon_id = record_json
        .get("taxonID")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let date_identified = record_json
        .get("createdAt")
        .and_then(|v| v.as_str())
        .and_then(parse_naive_datetime)
        .map(|nd| chrono::TimeZone::from_utc_datetime(&Utc, &nd))
        .unwrap_or(fallback_time);

    Ok(UpsertIdentificationParams {
        uri,
        cid,
        did,
        subject_uri,
        subject_cid,
        scientific_name,
        taxon_rank,
        taxon_id,
        date_identified,
        kingdom,
        // Resolved by the taxonomy resolver before upsert; the JSON record
        // carries no consensus taxon information.
        accepted_taxon_key: None,
    })
}

/// Convert a comment record JSON to database params.
pub fn comment_from_json(
    record_json: &Value,
    uri: String,
    cid: String,
    did: String,
    fallback_time: DateTime<Utc>,
) -> Result<UpsertCommentParams, ProcessingError> {
    let record_str = record_json.to_string();
    let record: Comment =
        serde_json::from_str(&record_str).map_err(ProcessingError::Deserialization)?;

    let created_at = parse_naive_datetime(&record.created_at.to_string())
        .map(|nd| chrono::TimeZone::from_utc_datetime(&Utc, &nd))
        .unwrap_or(fallback_time);

    Ok(UpsertCommentParams {
        uri,
        cid,
        did,
        subject_uri: record.subject.uri.to_string(),
        subject_cid: record.subject.cid.to_string(),
        body: record.body.to_string(),
        reply_to_uri: record.reply_to.as_ref().map(|r| r.uri.to_string()),
        reply_to_cid: record.reply_to.as_ref().map(|r| r.cid.to_string()),
        created_at,
    })
}

/// A top-level string field of a raw record, if present and non-empty.
fn json_str(record_json: &Value, key: &str) -> Option<String> {
    record_json
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Convert a `bio.lexicons.temp.v0-1.remark` record JSON to database params.
///
/// The lexicon carries no timestamp, so there is no `created_at`: ordering,
/// where it matters at all, falls back to `indexed_at` and the rkey TID.
pub fn remark_from_json(
    record_json: &Value,
    uri: String,
    cid: String,
    did: String,
) -> Result<UpsertRemarkParams, ProcessingError> {
    let record_str = record_json.to_string();
    let record: Remark =
        serde_json::from_str(&record_str).map_err(ProcessingError::Deserialization)?;

    Ok(UpsertRemarkParams {
        uri,
        cid,
        did,
        subject_uri: record.subject.to_string(),
        dwc_term: record.dwc_term.as_str().to_string(),
        body: record.body.to_string(),
        license: record.license.as_ref().map(|l| l.as_str().to_string()),
    })
}

/// The occurrence/taxon fields extracted from one side of an interaction.
/// Both `subject_a` and `subject_b` flatten into the same four columns, so
/// the extraction lives in one place to keep the two sides from drifting.
struct SubjectFields {
    occurrence_uri: Option<String>,
    occurrence_cid: Option<String>,
    taxon_name: Option<String>,
    kingdom: Option<String>,
}

fn extract_subject_fields(subject: &InteractionSubject) -> SubjectFields {
    SubjectFields {
        occurrence_uri: subject.occurrence.as_ref().map(|o| o.uri.to_string()),
        occurrence_cid: subject.occurrence.as_ref().map(|o| o.cid.to_string()),
        taxon_name: subject
            .taxon
            .as_ref()
            .map(|t| t.scientific_name.to_string()),
        kingdom: subject
            .taxon
            .as_ref()
            .and_then(|t| t.kingdom.as_ref().map(|s| s.to_string())),
    }
}

/// Convert an interaction record JSON to database params.
pub fn interaction_from_json(
    record_json: &Value,
    uri: String,
    cid: String,
    did: String,
    fallback_time: DateTime<Utc>,
) -> Result<UpsertInteractionParams, ProcessingError> {
    let record_str = record_json.to_string();
    let record: Interaction =
        serde_json::from_str(&record_str).map_err(ProcessingError::Deserialization)?;

    let created_at = parse_datetime(&record.created_at.to_string()).unwrap_or(fallback_time);

    let subject_a = extract_subject_fields(&record.subject_a);
    let subject_b = extract_subject_fields(&record.subject_b);

    Ok(UpsertInteractionParams {
        uri,
        cid,
        did,
        subject_a_occurrence_uri: subject_a.occurrence_uri,
        subject_a_occurrence_cid: subject_a.occurrence_cid,
        subject_a_taxon_name: subject_a.taxon_name,
        subject_a_kingdom: subject_a.kingdom,
        subject_b_occurrence_uri: subject_b.occurrence_uri,
        subject_b_occurrence_cid: subject_b.occurrence_cid,
        subject_b_taxon_name: subject_b.taxon_name,
        subject_b_kingdom: subject_b.kingdom,
        interaction_type: record.interaction_type.as_ref().to_string(),
        direction: record.direction.to_string(),
        comment: record.comment.map(|s| s.to_string()),
        created_at,
    })
}

/// Convert a like record JSON to database params.
pub fn like_from_json(
    record_json: &Value,
    uri: String,
    cid: String,
    did: String,
    fallback_time: DateTime<Utc>,
) -> Result<CreateLikeParams, ProcessingError> {
    let record_str = record_json.to_string();
    let record: observing_lexicons::ing_observ::temp::like::Like =
        serde_json::from_str(&record_str).map_err(ProcessingError::Deserialization)?;

    let created_at = parse_naive_datetime(&record.created_at.to_string())
        .unwrap_or_else(|| fallback_time.naive_utc());

    Ok(CreateLikeParams {
        uri,
        cid,
        did,
        subject_uri: record.subject.uri.to_string(),
        subject_cid: record.subject.cid.to_string(),
        created_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Timelike};
    use jacquard_lexicon::schema::LexiconSchema;
    use observing_lexicons::bio_lexicons::temp::v0_1::identification::Identification;
    use observing_lexicons::ing_observ::temp::like::Like;

    fn ts(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn expand_event_date_covers_lexicon_examples() {
        // Single date.
        let b = expand_event_date("1963-03-08").unwrap();
        assert_eq!(b.start, ts("1963-03-08T00:00:00Z"));
        assert_eq!(b.end, ts("1963-03-09T00:00:00Z"));

        // Year only.
        let b = expand_event_date("1971").unwrap();
        assert_eq!(b.start, ts("1971-01-01T00:00:00Z"));
        assert_eq!(b.end, ts("1972-01-01T00:00:00Z"));

        // Year-month (December exercises the year rollover).
        let b = expand_event_date("1906-06").unwrap();
        assert_eq!(b.start, ts("1906-06-01T00:00:00Z"));
        assert_eq!(b.end, ts("1906-07-01T00:00:00Z"));
        assert_eq!(
            expand_event_date("1906-12").unwrap().end,
            ts("1907-01-01T00:00:00Z")
        );

        // Full date-time with offset, normalized to UTC.
        let b = expand_event_date("1963-03-08T14:07:00-06:00").unwrap();
        assert_eq!(b.start, ts("1963-03-08T20:07:00Z"));
        assert_eq!(b.end, ts("1963-03-08T20:07:01Z"));

        // Interval: start of the first day through end of the last day.
        let b = expand_event_date("1995-05-21/1995-05-23").unwrap();
        assert_eq!(b.start, ts("1995-05-21T00:00:00Z"));
        assert_eq!(b.end, ts("1995-05-24T00:00:00Z"));
    }

    #[test]
    fn expand_event_date_accepts_fractional_second_rfc3339() {
        // What the frontend actually sends: `Date#toISOString()` includes
        // milliseconds, which is valid RFC 3339 but not valid EDTF.
        let b = expand_event_date("2026-06-15T19:37:00.000Z").unwrap();
        assert_eq!(b.start, ts("2026-06-15T19:37:00Z"));
        assert_eq!(b.end, ts("2026-06-15T19:37:01Z"));
    }

    #[test]
    fn expand_event_date_mixed_precision_interval() {
        // Reduced-precision bounds expand to their own day/month/year extents.
        let b = expand_event_date("1995-05/1996").unwrap();
        assert_eq!(b.start, ts("1995-05-01T00:00:00Z"));
        assert_eq!(b.end, ts("1997-01-01T00:00:00Z"));
    }

    #[test]
    fn expand_event_date_handles_edtf_unspecified_and_uncertain() {
        // Unspecified digits widen to a decade / century.
        let b = expand_event_date("196X").unwrap();
        assert_eq!(b.start, ts("1960-01-01T00:00:00Z"));
        assert_eq!(b.end, ts("1970-01-01T00:00:00Z"));
        let b = expand_event_date("19XX").unwrap();
        assert_eq!(b.start, ts("1900-01-01T00:00:00Z"));
        assert_eq!(b.end, ts("2000-01-01T00:00:00Z"));

        // Uncertainty/approximation flags don't change the bounds.
        let b = expand_event_date("1984?").unwrap();
        assert_eq!(b.start, ts("1984-01-01T00:00:00Z"));
        assert_eq!(b.end, ts("1985-01-01T00:00:00Z"));

        // An unspecified month/day still resolves to its containing extent.
        let b = expand_event_date("1931-XX").unwrap();
        assert_eq!(b.start, ts("1931-01-01T00:00:00Z"));
        assert_eq!(b.end, ts("1932-01-01T00:00:00Z"));
        let b = expand_event_date("1931-08-XX").unwrap();
        assert_eq!(b.start, ts("1931-08-01T00:00:00Z"));
        assert_eq!(b.end, ts("1931-09-01T00:00:00Z"));
    }

    #[test]
    fn expand_event_date_rejects_unsortable() {
        assert!(expand_event_date("").is_none());
        assert!(expand_event_date("not a date").is_none());
        assert!(expand_event_date("1995-13").is_none()); // invalid month
        assert!(expand_event_date("2000/1999").is_none()); // inverted interval
        assert!(expand_event_date("2019/..").is_none()); // open-ended interval
        assert!(expand_event_date("/2019").is_none()); // unknown start
    }

    /// Asserts the JSON fixture is a structurally valid record under its
    /// declared lexicon: it deserializes into the typed lexicon struct *and*
    /// satisfies the schema's runtime constraint checks (maxLength, enum
    /// values, required fields, etc.). This proves a fixture is something a
    /// real PDS could produce — not just JSON that happens to flow through a
    /// `*_from_json` parser. Every happy-path test below validates its
    /// fixture this way before exercising the parser, so any drift between
    /// the test fixtures and the lexicon definitions surfaces immediately.
    fn assert_valid_lexicon<T>(record: &serde_json::Value)
    where
        T: for<'de> serde::Deserialize<'de> + LexiconSchema,
    {
        let typed: T = T::deserialize(record)
            .unwrap_or_else(|e| panic!("fixture failed to deserialize as {}: {e}", T::nsid()));
        typed.validate().unwrap_or_else(|e| {
            panic!("fixture violated {} lexicon constraints: {e:?}", T::nsid())
        });
    }

    #[test]
    fn test_parse_datetime_utc() {
        let dt = parse_datetime("2024-01-15T12:00:00Z").unwrap();
        assert_eq!(dt.year(), 2024);
        assert_eq!(dt.month(), 1);
        assert_eq!(dt.day(), 15);
        assert_eq!(dt.hour(), 12);
    }

    #[test]
    fn test_parse_datetime_with_offset() {
        let dt = parse_datetime("2024-01-15T12:00:00+05:00").unwrap();
        assert_eq!(dt.hour(), 7);
    }

    #[test]
    fn test_parse_datetime_with_millis() {
        let dt = parse_datetime("2024-06-15T08:30:45.123Z").unwrap();
        assert_eq!(dt.year(), 2024);
        assert_eq!(dt.minute(), 30);
    }

    #[test]
    fn test_parse_datetime_invalid() {
        assert!(parse_datetime("").is_none());
        assert!(parse_datetime("not a date").is_none());
        assert!(parse_datetime("2024-01-15").is_none());
    }

    #[test]
    fn test_parse_naive_datetime_utc() {
        let dt = parse_naive_datetime("2024-01-15T12:00:00Z").unwrap();
        assert_eq!(dt.year(), 2024);
        assert_eq!(dt.hour(), 12);
    }

    #[test]
    fn test_parse_naive_datetime_converts_to_utc() {
        let dt = parse_naive_datetime("2024-01-15T12:00:00+05:00").unwrap();
        assert_eq!(dt.hour(), 7);
    }

    #[test]
    fn test_parse_naive_datetime_invalid() {
        assert!(parse_naive_datetime("").is_none());
        assert!(parse_naive_datetime("garbage").is_none());
    }

    /// Baseline happy-path coverage for `identification_from_json`. Locks in
    /// the current field mapping so future divergence between the appview
    /// write path and the ingester surfaces here.
    #[test]
    fn test_identification_from_json_happy_path() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.identification",
            "scientificName": "Quercus alba",
            "taxonRank": "species",
            "kingdom": "Plantae",
            "taxonID": "https://www.gbif.org/species/2879737",
            "occurrence": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            },
            "createdAt": "2024-06-15T08:30:45Z"
        });

        assert_valid_lexicon::<Identification>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = identification_from_json(
            &record,
            "at://did:plc:identifier/bio.lexicons.temp.v0-1.identification/xyz".to_string(),
            "bafyreiident".to_string(),
            "did:plc:identifier".to_string(),
            fallback,
        )
        .expect("record should parse");

        assert_eq!(params.scientific_name, "Quercus alba");
        assert_eq!(params.taxon_rank.as_deref(), Some("species"));
        assert_eq!(params.kingdom.as_deref(), Some("Plantae"));
        assert_eq!(
            params.taxon_id.as_deref(),
            Some("https://www.gbif.org/species/2879737")
        );
        assert_eq!(
            params.subject_uri,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc"
        );
        assert_eq!(params.subject_cid, "bafyreioccurrence");
        // createdAt is parsed via parse_naive_datetime, then lifted to DateTime<Utc>.
        assert_eq!(
            params.date_identified.date_naive().to_string(),
            "2024-06-15"
        );
    }

    /// `identification_from_json` falls back to the supplied time when the
    /// record's `createdAt` is missing or unparseable. Pins the fallback
    /// behavior so the ingester (which passes the firehose event time) and
    /// the appview (which would pass `Utc::now()`) stay aligned.
    #[test]
    fn test_identification_from_json_uses_fallback_time() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.identification",
            "scientificName": "Quercus alba",
            "occurrence": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            }
            // no createdAt
        });

        assert_valid_lexicon::<Identification>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-03-20T15:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = identification_from_json(
            &record,
            "uri".into(),
            "cid".into(),
            "did:plc:x".into(),
            fallback,
        )
        .expect("record should parse without createdAt");

        assert_eq!(params.date_identified, fallback);
    }

    /// Regression guard: `taxonID` is the canonical Darwin Core casing
    /// (uppercase ID) per the bio.lexicons.temp.v0-1.identification schema on
    /// lexicons.bio. A prior bug read the camelCased `taxonId`, silently
    /// dropping inbound values — including the iNaturalist URLs produced by
    /// the import script. This test pins both halves:
    ///   - `taxonID` (canonical) → extracted into `params.taxon_id`
    ///   - `taxonId` (wrong case) → not silently picked up
    #[test]
    fn test_identification_from_json_extracts_canonical_taxon_id_casing() {
        // Half 1: canonical casing with an iNaturalist URL flows through.
        let canonical = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.identification",
            "scientificName": "Danaus plexippus",
            "taxonID": "https://www.inaturalist.org/taxa/48662",
            "occurrence": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            },
            "createdAt": "2024-06-15T08:30:45Z"
        });

        // Validates against the typed lexicon struct + runtime schema
        // constraints, so any future schema drift on `taxonID` (renamed,
        // re-cased, removed) surfaces here before the parser assertion.
        assert_valid_lexicon::<Identification>(&canonical);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = identification_from_json(
            &canonical,
            "uri".into(),
            "cid".into(),
            "did:plc:x".into(),
            fallback,
        )
        .expect("record with canonical taxonID should parse");
        assert_eq!(
            params.taxon_id.as_deref(),
            Some("https://www.inaturalist.org/taxa/48662"),
            "canonical taxonID (Darwin Core casing) must flow through to params.taxon_id"
        );

        // Half 2: camelCased `taxonId` must not be silently accepted. If a
        // future refactor re-introduces the wrong casing in the parser, this
        // assertion fails and forces a decision rather than a silent drop.
        let wrong_case = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.identification",
            "scientificName": "Danaus plexippus",
            "taxonId": "https://www.inaturalist.org/taxa/48662",
            "occurrence": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            }
        });

        let params = identification_from_json(
            &wrong_case,
            "uri".into(),
            "cid".into(),
            "did:plc:x".into(),
            fallback,
        )
        .expect("record without taxonID is still structurally valid");
        assert!(
            params.taxon_id.is_none(),
            "wrong-cased `taxonId` must not be picked up by the parser"
        );
    }

    /// Baseline happy-path coverage for `comment_from_json`.
    #[test]
    fn test_comment_from_json_happy_path() {
        let record = serde_json::json!({
            "$type": "ing.observ.temp.comment",
            "subject": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            },
            "body": "Nice find — looks like a juvenile.",
            "createdAt": "2024-06-15T08:30:45Z"
        });

        assert_valid_lexicon::<Comment>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = comment_from_json(
            &record,
            "at://did:plc:commenter/ing.observ.temp.comment/xyz".to_string(),
            "bafyreicomment".to_string(),
            "did:plc:commenter".to_string(),
            fallback,
        )
        .expect("record should parse");

        assert_eq!(params.body, "Nice find — looks like a juvenile.");
        assert_eq!(
            params.subject_uri,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc"
        );
        assert_eq!(params.subject_cid, "bafyreioccurrence");
        assert!(params.reply_to_uri.is_none());
        assert!(params.reply_to_cid.is_none());
    }

    /// `comment_from_json` carries `replyTo` strong refs through to the
    /// `reply_to_uri` / `reply_to_cid` columns. This is the only place
    /// threaded discussion state is reconstructed in the DB.
    #[test]
    fn test_comment_from_json_threaded_reply() {
        let record = serde_json::json!({
            "$type": "ing.observ.temp.comment",
            "subject": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            },
            "replyTo": {
                "uri": "at://did:plc:other/ing.observ.temp.comment/parent",
                "cid": "bafyreiparentcomment"
            },
            "body": "Agreed!",
            "createdAt": "2024-06-15T08:35:00Z"
        });

        assert_valid_lexicon::<Comment>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = comment_from_json(
            &record,
            "uri".into(),
            "cid".into(),
            "did:plc:replier".into(),
            fallback,
        )
        .expect("record should parse");

        assert_eq!(
            params.reply_to_uri.as_deref(),
            Some("at://did:plc:other/ing.observ.temp.comment/parent")
        );
        assert_eq!(params.reply_to_cid.as_deref(), Some("bafyreiparentcomment"));
    }

    /// Baseline happy-path coverage for `interaction_from_json`. Covers the
    /// "both subjects reference an occurrence" shape — the only path the
    /// interaction lexicon supports without taxon-only references.
    #[test]
    fn test_interaction_from_json_happy_path_both_occurrences() {
        let record = serde_json::json!({
            "$type": "ing.observ.temp.interaction",
            "subjectA": {
                "occurrence": {
                    "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/predator",
                    "cid": "bafyreipred"
                }
            },
            "subjectB": {
                "occurrence": {
                    "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/prey",
                    "cid": "bafyreiprey"
                }
            },
            "interactionType": "predation",
            "direction": "AtoB",
            "comment": "Caught mid-strike.",
            "createdAt": "2024-06-15T08:30:45Z"
        });

        assert_valid_lexicon::<Interaction>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = interaction_from_json(
            &record,
            "at://did:plc:observer/ing.observ.temp.interaction/xyz".to_string(),
            "bafyreiinter".to_string(),
            "did:plc:observer".to_string(),
            fallback,
        )
        .expect("record should parse");

        assert_eq!(params.interaction_type, "predation");
        assert_eq!(params.direction, "AtoB");
        assert_eq!(params.comment.as_deref(), Some("Caught mid-strike."));
        assert_eq!(
            params.subject_a_occurrence_uri.as_deref(),
            Some("at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/predator")
        );
        assert_eq!(
            params.subject_b_occurrence_uri.as_deref(),
            Some("at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/prey")
        );
        // No taxon references on either side
        assert!(params.subject_a_taxon_name.is_none());
        assert!(params.subject_b_taxon_name.is_none());
    }

    /// `interaction_from_json` should pull taxon scientific names through
    /// when subjects use the taxon-only shape (no concrete occurrence).
    #[test]
    fn test_interaction_from_json_taxon_only_subject() {
        let record = serde_json::json!({
            "$type": "ing.observ.temp.interaction",
            "subjectA": {
                "occurrence": {
                    "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/bee",
                    "cid": "bafyreibee"
                }
            },
            "subjectB": {
                "taxon": {
                    "scientificName": "Trifolium repens",
                    "kingdom": "Plantae"
                }
            },
            "interactionType": "pollination",
            "direction": "AtoB",
            "createdAt": "2024-06-15T08:30:45Z"
        });

        assert_valid_lexicon::<Interaction>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = interaction_from_json(
            &record,
            "uri".into(),
            "cid".into(),
            "did:plc:observer".into(),
            fallback,
        )
        .expect("record should parse");

        assert_eq!(
            params.subject_b_taxon_name.as_deref(),
            Some("Trifolium repens")
        );
        assert_eq!(params.subject_b_kingdom.as_deref(), Some("Plantae"));
        assert!(params.subject_b_occurrence_uri.is_none());
    }

    /// Baseline happy-path coverage for `like_from_json`.
    #[test]
    fn test_like_from_json_happy_path() {
        let record = serde_json::json!({
            "$type": "ing.observ.temp.like",
            "subject": {
                "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc",
                "cid": "bafyreioccurrence"
            },
            "createdAt": "2024-06-15T08:30:45Z"
        });

        assert_valid_lexicon::<Like>(&record);

        let fallback = DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let params = like_from_json(
            &record,
            "at://did:plc:liker/ing.observ.temp.like/xyz".to_string(),
            "bafyreilike".to_string(),
            "did:plc:liker".to_string(),
            fallback,
        )
        .expect("record should parse");

        assert_eq!(
            params.subject_uri,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/abc"
        );
        assert_eq!(params.subject_cid, "bafyreioccurrence");
        assert_eq!(params.did, "did:plc:liker");
        assert_eq!(params.created_at.date().to_string(), "2024-06-15");
    }

    /// `occurrence_from_json` is the single conversion both the appview and
    /// the ingester use to turn a PDS occurrence record into a DB row. The
    /// appview's create path writes occurrences in the
    /// `bio.lexicons.temp.v0-1.occurrence` shape, where images are referenced via
    /// `media` strong refs to separate `bio.lexicons.temp.v0-1.media`
    /// records — there is no inline `blobs` field on the occurrence itself.
    ///
    /// Resolving those strong refs requires HTTP calls to the author's PDS,
    /// which the synchronous `observing-db` layer intentionally does not do;
    /// the ingester fetches and converts them in a follow-up step. This test
    /// covers the first half of that pipeline: the parser must surface the
    /// strong refs so the ingester has something to resolve.
    #[test]
    fn test_occurrence_from_json_extracts_media_refs() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "coordinateUncertaintyInMeters": 10,
            "eventDate": "2024-06-15T08:30:45.123Z",
            "media": [
                {
                    "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.media/abc123",
                    "cid": "bafyreiabc123"
                },
                {
                    "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.media/def456",
                    "cid": "bafyreidef456"
                }
            ]
        });

        // Pin down that the fixture really is a valid bio.lexicons.temp.v0-1.occurrence
        // — the regression is "we lose photos on a structurally valid record",
        // not "we mishandle malformed input".
        assert_valid_lexicon::<Occurrence>(&record);

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".to_string(),
            "bafyreioccurrence".to_string(),
            "did:plc:author".to_string(),
            Utc::now(),
        )
        .expect("record should parse");

        assert_eq!(
            parsed.associated_media_refs,
            vec![
                AssociatedMediaRef {
                    uri: "at://did:plc:author/bio.lexicons.temp.v0-1.media/abc123".into(),
                    cid: "bafyreiabc123".into(),
                },
                AssociatedMediaRef {
                    uri: "at://did:plc:author/bio.lexicons.temp.v0-1.media/def456".into(),
                    cid: "bafyreidef456".into(),
                },
            ],
            "occurrence_from_json must surface media strong refs so the \
             ingester can resolve them; without this, ingester-only writes lose \
             every photo on new observations"
        );
        assert_eq!(
            parsed.params.associated_media,
            OccurrenceMedia::Unresolved,
            "synchronous parser should not populate associated_media from strong \
             refs — that is the ingester's async job — but must not clear it either"
        );
    }

    /// `externalRecords` cross-links this occurrence to the same observation
    /// held elsewhere (iNaturalist, another AT Protocol lexicon). The parser
    /// stores it as JSONB in the record's own shape so the appview can hand it
    /// to clients without a second lookup; `service` is optional per the
    /// lexicon and must survive being absent.
    #[test]
    fn test_occurrence_from_json_extracts_external_records() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15",
            "externalRecords": [
                {
                    "uri": "https://www.inaturalist.org/observations/123456789",
                    "service": "inaturalist"
                },
                {
                    "uri": "at://did:plc:other/app.gainforest.dwc.occurrence/3mu252kzh4y2h"
                }
            ]
        });

        assert_valid_lexicon::<Occurrence>(&record);

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".to_string(),
            "bafyreioccurrence".to_string(),
            "did:plc:author".to_string(),
            Utc::now(),
        )
        .expect("record should parse");

        let entries: Vec<ExternalRecordEntry> = serde_json::from_value(
            parsed
                .params
                .external_records
                .expect("externalRecords should be extracted"),
        )
        .expect("stored JSON should round-trip into typed entries");

        assert_eq!(
            entries,
            vec![
                ExternalRecordEntry {
                    uri: "https://www.inaturalist.org/observations/123456789".into(),
                    service: Some("inaturalist".into()),
                },
                ExternalRecordEntry {
                    uri: "at://did:plc:other/app.gainforest.dwc.occurrence/3mu252kzh4y2h".into(),
                    service: None,
                },
            ]
        );
    }

    /// A record without `externalRecords` must leave the column NULL rather
    /// than storing an empty array — the upsert COALESCEs this column, and an
    /// empty array would read as "present" and block a later backfill.
    #[test]
    fn test_occurrence_from_json_omits_empty_external_records() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15",
            "externalRecords": []
        });

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".to_string(),
            "bafyreioccurrence".to_string(),
            "did:plc:author".to_string(),
            Utc::now(),
        )
        .expect("record should parse");

        assert!(parsed.params.external_records.is_none());
    }

    /// `occurrenceRemarksID` / `eventRemarksID` are stored verbatim so reads
    /// can resolve them against `remarks`, whichever record arrives first.
    #[test]
    fn test_occurrence_from_json_keeps_remark_references() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15",
            "occurrenceRemarksID": "at://did:plc:author/bio.lexicons.temp.v0-1.remark/aaa",
            "eventRemarksID": "at://did:plc:author/bio.lexicons.temp.v0-1.remark/bbb"
        });

        assert_valid_lexicon::<Occurrence>(&record);

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".to_string(),
            "bafyreioccurrence".to_string(),
            "did:plc:author".to_string(),
            Utc::now(),
        )
        .expect("record should parse");

        assert_eq!(
            parsed.params.occurrence_remarks_uri.as_deref(),
            Some("at://did:plc:author/bio.lexicons.temp.v0-1.remark/aaa")
        );
        assert_eq!(
            parsed.params.event_remarks_uri.as_deref(),
            Some("at://did:plc:author/bio.lexicons.temp.v0-1.remark/bbb")
        );
    }

    #[test]
    fn test_remark_from_json_happy_path() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.remark",
            "subject": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz",
            "dwcTerm": "occurrenceRemarks",
            "body": "Feeding on milkweed at the trail edge.",
            "license": "https://creativecommons.org/licenses/by/4.0/"
        });

        assert_valid_lexicon::<Remark>(&record);

        let params = remark_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.remark/aaa".to_string(),
            "bafyreiremark".to_string(),
            "did:plc:author".to_string(),
        )
        .expect("record should parse");

        assert_eq!(
            params.subject_uri,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz"
        );
        assert_eq!(params.dwc_term, "occurrenceRemarks");
        assert_eq!(params.body, "Feeding on milkweed at the trail edge.");
        assert_eq!(
            params.license.as_deref(),
            Some("https://creativecommons.org/licenses/by/4.0/")
        );
    }

    /// `dwcTerm` is an open vocabulary: an unfamiliar term is kept verbatim.
    #[test]
    fn test_remark_from_json_keeps_unknown_term() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.remark",
            "subject": "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz",
            "dwcTerm": "georeferenceRemarks",
            "body": "Coordinates from a trail map."
        });

        let params = remark_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.remark/aaa".to_string(),
            "bafyreiremark".to_string(),
            "did:plc:author".to_string(),
        )
        .expect("record should parse");

        assert_eq!(params.dwc_term, "georeferenceRemarks");
        assert!(params.license.is_none());
    }

    /// Records published before the `associatedMedia` → `media` lexicon rename
    /// still carry the legacy key; the parser must keep resolving their photos.
    #[test]
    fn test_occurrence_from_json_falls_back_to_legacy_associated_media() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15T08:30:45.123Z",
            "associatedMedia": [
                {
                    "uri": "at://did:plc:author/bio.lexicons.temp.v0-1.media/abc123",
                    "cid": "bafyreiabc123"
                }
            ]
        });

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".to_string(),
            "bafyreioccurrence".to_string(),
            "did:plc:author".to_string(),
            Utc::now(),
        )
        .expect("record should parse");

        assert_eq!(
            parsed.associated_media_refs,
            vec![AssociatedMediaRef {
                uri: "at://did:plc:author/bio.lexicons.temp.v0-1.media/abc123".into(),
                cid: "bafyreiabc123".into(),
            }],
            "legacy associatedMedia strong refs must still resolve after the rename"
        );
    }

    fn parse_media(extra: serde_json::Value) -> OccurrenceMedia {
        let mut record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15",
        });
        record
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".to_string(),
            "bafyreioccurrence".to_string(),
            "did:plc:author".to_string(),
            Utc::now(),
        )
        .expect("record should parse")
        .params
        .associated_media
    }

    /// #1083: an edit that removes every photo writes a record with no
    /// `media`. That has to clear the stored photos, so it must parse as
    /// `None` rather than `Unresolved` (which keeps them).
    #[test]
    fn test_occurrence_from_json_without_media_clears_media() {
        assert_eq!(parse_media(serde_json::json!({})), OccurrenceMedia::None);
        assert_eq!(
            parse_media(serde_json::json!({ "media": [] })),
            OccurrenceMedia::None
        );
        assert_eq!(
            parse_media(serde_json::json!({ "blobs": [] })),
            OccurrenceMedia::None
        );
    }

    #[test]
    fn test_occurrence_from_json_stores_legacy_inline_blobs() {
        let blobs = serde_json::json!([{
            "image": { "$type": "blob", "ref": { "$link": "bafyblob" }, "mimeType": "image/jpeg", "size": 1 }
        }]);
        assert_eq!(
            parse_media(serde_json::json!({ "blobs": blobs.clone() })),
            OccurrenceMedia::Entries(blobs)
        );
    }

    /// `occurrence_from_json` falls back to the supplied time for `created_at`
    /// when the record's `createdAt` is missing. The ingester passes the
    /// firehose commit time, which is the right signal for feed ordering —
    /// using `event_date` instead would sort backdated observations (e.g. an
    /// observation taken last month but posted today) to the wrong place.
    #[test]
    fn test_occurrence_from_json_uses_fallback_time_for_created_at() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "coordinateUncertaintyInMeters": 10,
            "eventDate": "2024-06-15T08:30:45Z"
            // no createdAt
        });

        assert_valid_lexicon::<Occurrence>(&record);

        let fallback = DateTime::parse_from_rfc3339("2026-04-26T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".into(),
            "bafyreioccurrence".into(),
            "did:plc:author".into(),
            fallback,
        )
        .expect("record should parse without createdAt");

        assert_eq!(
            parsed.params.created_at, fallback,
            "missing createdAt must fall back to the firehose commit time, \
             not event_date — otherwise feeds sort by observation date"
        );
    }

    /// Survey-based occurrences carry no inline coordinates or eventDate —
    /// those live on the linked bio.lexicons.temp.v0-1.survey record. The
    /// occurrence lexicon marks those fields optional, so the parser must
    /// accept the record and let the database persist NULLs instead of
    /// rejecting it (which previously caused identifications to FK-violate).
    #[test]
    fn test_occurrence_from_json_accepts_survey_based_record() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "eventID": "at://did:plc:author/bio.lexicons.temp.v0-1.survey/3xyz",
            "taxonID": "https://www.inaturalist.org/taxa/63962",
            "organismQuantity": "1",
            "organismQuantityType": "individual-count"
            // no decimalLatitude/decimalLongitude/eventDate
        });

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".into(),
            "bafyreioccurrence".into(),
            "did:plc:author".into(),
            Utc::now(),
        )
        .expect("survey-based occurrence must parse with NULL location/event_date");

        assert!(parsed.params.latitude.is_none());
        assert!(parsed.params.longitude.is_none());
        assert!(parsed.params.event_date_start.is_none());
        assert!(parsed.params.event_date_end.is_none());
    }

    /// `organismQuantity` / `organismQuantityType` are surfaced from the
    /// lexicon into the upsert params. The quantity is free text; the type is
    /// normalized through the lexicon's open vocabulary (known values keep
    /// their canonical spelling, anything else round-trips verbatim).
    #[test]
    fn test_occurrence_from_json_extracts_organism_quantity() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15T08:30:45Z",
            "organismQuantity": "10-100",
            "organismQuantityType": "individuals"
        });

        assert_valid_lexicon::<Occurrence>(&record);

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".into(),
            "bafyreioccurrence".into(),
            "did:plc:author".into(),
            Utc::now(),
        )
        .expect("record should parse");

        assert_eq!(parsed.params.organism_quantity.as_deref(), Some("10-100"));
        assert_eq!(
            parsed.params.organism_quantity_type.as_deref(),
            Some("individuals")
        );
    }

    /// Records without the quantity fields leave both params as NULL.
    #[test]
    fn test_occurrence_from_json_omits_absent_organism_quantity() {
        let record = serde_json::json!({
            "$type": "bio.lexicons.temp.v0-1.occurrence",
            "decimalLatitude": "37.7749",
            "decimalLongitude": "-122.4194",
            "eventDate": "2024-06-15T08:30:45Z"
        });

        let parsed = occurrence_from_json(
            &record,
            "at://did:plc:author/bio.lexicons.temp.v0-1.occurrence/xyz".into(),
            "bafyreioccurrence".into(),
            "did:plc:author".into(),
            Utc::now(),
        )
        .expect("record should parse");

        assert!(parsed.params.organism_quantity.is_none());
        assert!(parsed.params.organism_quantity_type.is_none());
    }
}
