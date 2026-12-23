//! What each version of an occurrence gave an identifier to go on, so an
//! identification can be checked against edits made after it (#1213).
//!
//! An identification pins the CID of the occurrence it was based on. Comparing
//! that with the current CID would flag it after any edit, including ones that
//! don't matter to it (the iNaturalist link-back, a remark, the accepted
//! identification), so versions are compared by their [`Evidence`] instead.
//!
//! [`occurrences::upsert`](crate::occurrences::upsert) records the versions.

use crate::types::UpsertOccurrenceParams;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use std::collections::{HashMap, HashSet};
use ts_rs::TS;
use utoipa::ToSchema;

/// A part of an occurrence that an identification relies on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/", rename_all = "camelCase")]
pub enum EvidenceField {
    EventDate,
    Location,
    OrganismQuantity,
    Photos,
}

/// The parts of one occurrence version that an identification relies on, as
/// stored in `occurrence_versions.evidence`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Evidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_date_start: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_date_end: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinate_uncertainty_meters: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organism_quantity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organism_quantity_type: Option<String>,
    /// AT URIs of the media records the version lists. These come from the
    /// record itself, where the photos' blob CIDs would need each media record
    /// fetched, which can fail. `None` when unknown (seeded by the migration).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photos: Option<Vec<String>>,
}

/// The edit form keeps dates to the minute, so saving it drops any seconds.
const DATE_TOLERANCE: TimeDelta = TimeDelta::minutes(1);
/// About a metre. The edit form rounds coordinates.
const COORDINATE_TOLERANCE_DEGREES: f64 = 1e-5;

impl Evidence {
    pub fn from_params(p: &UpsertOccurrenceParams) -> Self {
        Self {
            event_date: p.event_date_raw.clone(),
            event_date_start: p.event_date_start,
            event_date_end: p.event_date_end,
            latitude: p.latitude,
            longitude: p.longitude,
            coordinate_uncertainty_meters: p.coordinate_uncertainty_meters,
            organism_quantity: p.organism_quantity.clone(),
            organism_quantity_type: p.organism_quantity_type.clone(),
            photos: Some(p.media_uris.clone()),
        }
    }

    /// The fields that differ between this version and a `later` one.
    ///
    /// Saving the edit form rewrites fields the user didn't touch: it drops
    /// seconds, rounds coordinates, and fills in a missing uncertainty or
    /// quantity type with its default. None of those count as a change.
    pub fn changed_fields(&self, later: &Evidence) -> Vec<EvidenceField> {
        [
            (EvidenceField::EventDate, self.same_date(later)),
            (EvidenceField::Location, self.same_location(later)),
            (EvidenceField::OrganismQuantity, self.same_quantity(later)),
            (EvidenceField::Photos, self.same_photos(later)),
        ]
        .into_iter()
        .filter_map(|(field, same)| (!same).then_some(field))
        .collect()
    }

    fn same_date(&self, other: &Evidence) -> bool {
        let close = |a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>| matches!((a, b), (Some(a), Some(b)) if (a - b).abs() < DATE_TOLERANCE);
        self.event_date == other.event_date
            || (close(self.event_date_start, other.event_date_start)
                && close(self.event_date_end, other.event_date_end))
    }

    fn same_location(&self, other: &Evidence) -> bool {
        let close = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() < COORDINATE_TOLERANCE_DEGREES,
            (a, b) => a.is_none() && b.is_none(),
        };
        close(self.latitude, other.latitude)
            && close(self.longitude, other.longitude)
            && same_if_both_given(
                &self.coordinate_uncertainty_meters,
                &other.coordinate_uncertainty_meters,
            )
    }

    fn same_quantity(&self, other: &Evidence) -> bool {
        self.organism_quantity == other.organism_quantity
            && same_if_both_given(&self.organism_quantity_type, &other.organism_quantity_type)
    }

    /// Reordering photos isn't a change.
    fn same_photos(&self, other: &Evidence) -> bool {
        match (&self.photos, &other.photos) {
            (Some(a), Some(b)) => {
                a.iter().collect::<HashSet<_>>() == b.iter().collect::<HashSet<_>>()
            }
            _ => true,
        }
    }
}

fn same_if_both_given<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// For each identification, what changed on its occurrence between the version
/// it pins and the current one, keyed by the identification's URI.
///
/// An identification is missing from the map when that isn't known: the pinned
/// version was never recorded, or the occurrence isn't indexed.
pub async fn changes_since_identifications(
    executor: impl sqlx::PgExecutor<'_>,
    identification_uris: &[String],
) -> Result<HashMap<String, Vec<EvidenceField>>, sqlx::Error> {
    if identification_uris.is_empty() {
        return Ok(HashMap::new());
    }

    let rows = sqlx::query!(
        r#"
        SELECT
            i.uri,
            pinned.evidence AS "pinned: Json<Evidence>",
            latest.evidence AS "latest: Json<Evidence>"
        FROM identifications i
        JOIN occurrences o ON o.uri = i.subject_uri
        JOIN occurrence_versions pinned
            ON pinned.uri = i.subject_uri AND pinned.cid = i.subject_cid
        JOIN occurrence_versions latest
            ON latest.uri = o.uri AND latest.cid = o.cid
        WHERE i.uri = ANY($1)
        "#,
        identification_uris,
    )
    .fetch_all(executor)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| (r.uri, r.pinned.changed_fields(&r.latest)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use EvidenceField::*;

    fn at(rfc3339: &str) -> DateTime<Utc> {
        rfc3339.parse().unwrap()
    }

    fn dated(raw: &str, start: &str, end: &str) -> Evidence {
        Evidence {
            event_date: Some(raw.into()),
            event_date_start: Some(at(start)),
            event_date_end: Some(at(end)),
            ..base()
        }
    }

    fn base() -> Evidence {
        Evidence {
            event_date: Some("2026-06-15T10:30:20Z".into()),
            event_date_start: Some(at("2026-06-15T10:30:20Z")),
            event_date_end: Some(at("2026-06-15T10:30:21Z")),
            latitude: Some(37.774_912_34),
            longitude: Some(-122.419_412_34),
            coordinate_uncertainty_meters: Some(50),
            organism_quantity: Some("3".into()),
            organism_quantity_type: Some("individuals".into()),
            photos: Some(vec!["at://a/media/1".into(), "at://a/media/2".into()]),
        }
    }

    #[test]
    fn identical_versions_have_no_changes() {
        assert_eq!(base().changed_fields(&base()), []);
    }

    #[test]
    fn each_field_is_reported() {
        let moved_date = dated(
            "2026-06-16T10:30:00Z",
            "2026-06-16T10:30:00Z",
            "2026-06-16T10:30:01Z",
        );
        assert_eq!(base().changed_fields(&moved_date), [EventDate]);

        let moved = Evidence {
            latitude: Some(37.78),
            ..base()
        };
        assert_eq!(base().changed_fields(&moved), [Location]);

        let less_precise = Evidence {
            coordinate_uncertainty_meters: Some(5000),
            ..base()
        };
        assert_eq!(base().changed_fields(&less_precise), [Location]);

        let recounted = Evidence {
            organism_quantity: Some("4".into()),
            ..base()
        };
        assert_eq!(base().changed_fields(&recounted), [OrganismQuantity]);

        let photo_removed = Evidence {
            photos: Some(vec!["at://a/media/1".into()]),
            ..base()
        };
        assert_eq!(base().changed_fields(&photo_removed), [Photos]);
    }

    #[test]
    fn removed_fields_are_reported() {
        let emptied = Evidence {
            photos: Some(vec![]),
            ..Evidence::default()
        };
        assert_eq!(
            base().changed_fields(&emptied),
            [EventDate, Location, OrganismQuantity, Photos]
        );
    }

    #[test]
    fn what_the_edit_form_rewrites_is_not_a_change() {
        let mut resaved = dated(
            "2026-06-15T10:30:00.000Z",
            "2026-06-15T10:30:00Z",
            "2026-06-15T10:30:01Z",
        );
        resaved.latitude = Some(37.774_912);
        resaved.longitude = Some(-122.419_412);
        assert_eq!(base().changed_fields(&resaved), []);

        let without_defaults = Evidence {
            coordinate_uncertainty_meters: None,
            organism_quantity_type: None,
            ..base()
        };
        assert_eq!(without_defaults.changed_fields(&base()), []);
    }

    #[test]
    fn reducing_a_date_to_its_day_is_a_change() {
        let day = dated("2026-06-15", "2026-06-15T00:00:00Z", "2026-06-16T00:00:00Z");
        assert_eq!(base().changed_fields(&day), [EventDate]);
    }

    #[test]
    fn unparseable_dates_compare_as_text() {
        let undated = |raw: &str| Evidence {
            event_date: Some(raw.into()),
            event_date_start: None,
            event_date_end: None,
            ..base()
        };
        assert_eq!(undated("2019/..").changed_fields(&undated("2019/..")), []);
        assert_eq!(
            undated("2019/..").changed_fields(&undated("2020/..")),
            [EventDate]
        );
    }

    #[test]
    fn reordered_or_unknown_photos_are_not_a_change() {
        let mut reordered = base();
        reordered.photos.as_mut().unwrap().reverse();
        assert_eq!(base().changed_fields(&reordered), []);

        let unknown = Evidence {
            photos: None,
            ..base()
        };
        assert_eq!(unknown.changed_fields(&base()), []);
        assert_eq!(base().changed_fields(&unknown), []);
    }
}
