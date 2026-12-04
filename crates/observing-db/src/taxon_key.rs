//! The key of a cached taxon: its source and that source's id.
//!
//! Stored in `taxa` and `identifications.accepted_taxon_key` as
//! `<source>:<id>` text. GBIF Backbone usages are `gbif:2880791`; Catalogue
//! of Life usages, whose ids are alphanumeric, are `col:7NFHZ`. The prefix
//! keeps ids from different checklists apart in one column.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A taxon key, such as `gbif:2880791` or `col:7NFHZ`.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, sqlx::Type,
)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct TaxonKey(String);

/// Source of GBIF Backbone keys and the `taxa` rows they key.
pub const GBIF: &str = "gbif";
/// Source of Catalogue of Life keys and the `taxa` rows they key.
pub const COL: &str = "col";

const GBIF_PREFIX: &str = "gbif:";
const COL_PREFIX: &str = "col:";

impl TaxonKey {
    /// The key of a GBIF Backbone usage.
    pub fn gbif(usage_key: i64) -> Self {
        Self(format!("{GBIF_PREFIX}{usage_key}"))
    }

    /// The key of a Catalogue of Life usage, e.g. `7NFHZ`.
    pub fn col(id: &str) -> Self {
        Self(format!("{COL_PREFIX}{id}"))
    }

    /// The GBIF usage key, when this is a GBIF key.
    pub fn as_gbif(&self) -> Option<i64> {
        self.0.strip_prefix(GBIF_PREFIX)?.parse().ok()
    }

    /// The Catalogue of Life id, when this is a COL key.
    pub fn as_col(&self) -> Option<&str> {
        self.0.strip_prefix(COL_PREFIX)
    }

    /// The source this key belongs to (`gbif`, `col`), from its prefix.
    pub fn source(&self) -> Option<&str> {
        self.0.split_once(':').map(|(source, _)| source)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TaxonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gbif_keys_round_trip() {
        let key = TaxonKey::gbif(2880791);
        assert_eq!(key.as_str(), "gbif:2880791");
        assert_eq!(key.as_gbif(), Some(2880791));
        assert_eq!(key.as_col(), None);
        assert_eq!(key.source(), Some(GBIF));
    }

    #[test]
    fn col_keys_round_trip() {
        let key = TaxonKey::col("7NFHZ");
        assert_eq!(key.as_str(), "col:7NFHZ");
        assert_eq!(key.as_col(), Some("7NFHZ"));
        assert_eq!(key.as_gbif(), None);
        assert_eq!(key.source(), Some(COL));
    }

    #[test]
    fn serializes_as_a_bare_string() {
        assert_eq!(
            serde_json::to_value(TaxonKey::gbif(42)).unwrap(),
            serde_json::json!("gbif:42")
        );
    }
}
