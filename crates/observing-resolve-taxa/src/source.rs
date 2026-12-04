//! Which checklist a resolution pass resolves against.
//!
//! `TAXONOMY_SOURCE=gbif` (the default) keeps the GBIF Backbone;
//! `TAXONOMY_SOURCE=col` switches to the Catalogue of Life. A pass only
//! stamps keys of its own source: cached rows and `taxon_id`s from the other
//! one are left for a later pass (or the migration to COL) to handle.

use std::fmt;
use std::str::FromStr;

use observing_db::taxon_key::TaxonKey;
use observing_db::taxonomy_resolver::{ResolveError, TaxonomyUpstream, UpstreamMatch};
use observing_taxonomy_col::ColUpstream;
use observing_taxonomy_gbif::GbifUpstream;

/// Environment variable naming the [`TaxonomySource`].
pub const TAXONOMY_SOURCE_VAR: &str = "TAXONOMY_SOURCE";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaxonomySource {
    /// The GBIF Backbone Taxonomy.
    #[default]
    Gbif,
    /// The Catalogue of Life eXtended Release, through ChecklistBank.
    Col,
}

impl TaxonomySource {
    /// Parse an optional setting: unset or blank is the default, GBIF.
    pub fn from_setting(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim) {
            None | Some("") => Ok(Self::default()),
            Some(v) => v.parse(),
        }
    }
}

impl FromStr for TaxonomySource {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gbif" => Ok(Self::Gbif),
            "col" => Ok(Self::Col),
            other => Err(format!(
                "unknown taxonomy source {other:?}; expected \"gbif\" or \"col\""
            )),
        }
    }
}

impl fmt::Display for TaxonomySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gbif => "gbif",
            Self::Col => "col",
        })
    }
}

/// The upstream for a [`TaxonomySource`].
pub enum Upstream {
    Gbif(GbifUpstream),
    Col(ColUpstream),
}

impl Upstream {
    pub fn new(source: TaxonomySource) -> Self {
        match source {
            TaxonomySource::Gbif => Self::Gbif(GbifUpstream::new()),
            TaxonomySource::Col => Self::Col(ColUpstream::new()),
        }
    }
}

impl TaxonomyUpstream for Upstream {
    fn source(&self) -> &'static str {
        match self {
            Self::Gbif(u) => u.source(),
            Self::Col(u) => u.source(),
        }
    }

    async fn match_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<UpstreamMatch>, ResolveError> {
        match self {
            Self::Gbif(u) => u.match_name(scientific_name, kingdom_hint).await,
            Self::Col(u) => u.match_name(scientific_name, kingdom_hint).await,
        }
    }

    async fn match_name_fallback(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<UpstreamMatch>, ResolveError> {
        match self {
            Self::Gbif(u) => u.match_name_fallback(scientific_name, kingdom_hint).await,
            Self::Col(u) => u.match_name_fallback(scientific_name, kingdom_hint).await,
        }
    }

    async fn get_by_key(
        &self,
        taxon_key: &TaxonKey,
    ) -> Result<Option<UpstreamMatch>, ResolveError> {
        match self {
            Self::Gbif(u) => u.get_by_key(taxon_key).await,
            Self::Col(u) => u.get_by_key(taxon_key).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_blank_is_gbif() {
        assert_eq!(TaxonomySource::from_setting(None), Ok(TaxonomySource::Gbif));
        assert_eq!(
            TaxonomySource::from_setting(Some("  ")),
            Ok(TaxonomySource::Gbif)
        );
    }

    #[test]
    fn parses_either_source_in_any_case() {
        assert_eq!(
            TaxonomySource::from_setting(Some("COL")),
            Ok(TaxonomySource::Col)
        );
        assert_eq!("gbif".parse(), Ok(TaxonomySource::Gbif));
        assert!(TaxonomySource::from_setting(Some("itis")).is_err());
    }

    #[test]
    fn each_upstream_serves_its_source() {
        assert_eq!(Upstream::new(TaxonomySource::Gbif).source(), "gbif");
        assert_eq!(Upstream::new(TaxonomySource::Col).source(), "col");
    }
}
