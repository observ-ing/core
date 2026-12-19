//! Public response types for the taxonomy API and a thin in-process
//! [`TaxonomyClient`] facade over [`crate::taxonomy::GbifClient`] and
//! [`crate::taxonomy::ColClient`].
//!
//! Response shapes (`TaxonResult`, `TaxonDetail`, `ValidateResponse`, …) are
//! retained here as the canonical TS-bound types so generated bindings stay
//! stable across the service collapse.

use serde::{Deserialize, Serialize};
use std::fmt;
use ts_rs::TS;
use utoipa::ToSchema;

use crate::taxonomy::{ColClient, GbifClient};
use observing_resolve_taxa::source::TaxonomySource;

/// Error from the taxonomy resolver. Used to keep the `?`/`From` plumbing in
/// route handlers identical to the previous HTTP-client-era code.
#[derive(Debug)]
pub struct TaxonomyClientError(pub String);

impl fmt::Display for TaxonomyClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "taxonomy error: {}", self.0)
    }
}

impl From<observing_taxonomy_col::api::ApiError> for TaxonomyClientError {
    fn from(e: observing_taxonomy_col::api::ApiError) -> Self {
        Self(e.to_string())
    }
}

impl From<crate::taxonomy::GbifError> for TaxonomyClientError {
    fn from(e: crate::taxonomy::GbifError) -> Self {
        Self(e.to_string())
    }
}

/// In-process taxonomy facade over the GBIF Backbone and the Catalogue of
/// Life, so routes stay agnostic to which checklist `TAXONOMY_SOURCE` picks.
pub struct TaxonomyClient {
    source: TaxonomySource,
    gbif: GbifClient,
    col: ColClient,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename = "TaxaResult", export_to = "bindings/")]
#[schema(as = TaxaResult)]
pub struct TaxonResult {
    pub id: String,
    /// Stable URI for this taxon (`https://www.gbif.org/species/{key}` or
    /// `https://www.catalogueoflife.org/data/taxon/{id}`), suitable for
    /// Darwin Core dwc:taxonID. `None` when GBIF didn't supply a backbone
    /// key. Distinct from `id`, which is a path-based slug used for
    /// in-app taxon navigation.
    #[ts(optional)]
    pub taxon_id: Option<String>,
    pub scientific_name: String,
    #[ts(optional)]
    pub common_name: Option<String>,
    #[ts(optional)]
    pub photo_url: Option<String>,
    pub rank: String,
    #[ts(optional)]
    pub kingdom: Option<String>,
    #[ts(optional)]
    pub phylum: Option<String>,
    #[ts(optional)]
    pub class: Option<String>,
    #[ts(optional)]
    pub order: Option<String>,
    #[ts(optional)]
    pub family: Option<String>,
    #[ts(optional)]
    pub genus: Option<String>,
    #[ts(optional)]
    pub species: Option<String>,
    pub source: String,
    #[ts(optional)]
    pub conservation_status: Option<ConservationStatus>,
    /// In search results, the name of a synonym of this taxon that matched
    /// the query better than the taxon's own names did, so the result can
    /// say why it's there (e.g. "Eriobotrya japonica" for *Rhaphiolepis
    /// bibas*).
    #[ts(optional)]
    pub matched_synonym: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[ts(export, export_to = "bindings/")]
pub struct ConservationStatus {
    pub category: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct TaxonAncestor {
    pub id: String,
    pub name: String,
    pub rank: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct TaxonDescription {
    pub description: String,
    #[ts(optional)]
    pub r#type: Option<String>,
    #[ts(optional)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct TaxonReference {
    pub citation: String,
    #[ts(optional)]
    pub doi: Option<String>,
    #[ts(optional)]
    pub link: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct TaxonMedia {
    pub r#type: String,
    pub url: String,
    #[ts(optional)]
    pub title: Option<String>,
    #[ts(optional)]
    pub description: Option<String>,
    #[ts(optional)]
    pub source: Option<String>,
    #[ts(optional)]
    pub creator: Option<String>,
    #[ts(optional)]
    pub license: Option<String>,
}

/// One page of a taxon's direct children.
#[derive(Debug, Clone, Default)]
pub struct ChildrenPage {
    /// The children, deduplicated and filtered to accepted names, so there
    /// may be fewer than were asked for even when `has_more` is set.
    pub children: Vec<TaxonResult>,
    /// Whether the upstream has children past this page.
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct TaxonDetail {
    pub id: String,
    /// Stable URI for this taxon, suitable for Darwin Core dwc:taxonID: a
    /// GBIF species URI or a Catalogue of Life taxon URI. Like
    /// [`TaxonResult::taxon_id`], distinct from the path-based `id`.
    #[ts(optional)]
    pub taxon_id: Option<String>,
    pub scientific_name: String,
    #[ts(optional)]
    pub common_name: Option<String>,
    #[ts(optional)]
    pub photo_url: Option<String>,
    pub rank: String,
    #[ts(optional)]
    pub kingdom: Option<String>,
    #[ts(optional)]
    pub phylum: Option<String>,
    #[ts(optional)]
    pub class: Option<String>,
    #[ts(optional)]
    pub order: Option<String>,
    #[ts(optional)]
    pub family: Option<String>,
    #[ts(optional)]
    pub genus: Option<String>,
    #[ts(optional)]
    pub species: Option<String>,
    pub source: String,
    #[ts(optional)]
    pub conservation_status: Option<ConservationStatus>,
    #[ts(optional)]
    pub description: Option<String>,
    #[ts(optional)]
    pub wikidata_id: Option<String>,
    #[serde(default)]
    pub ancestors: Vec<TaxonAncestor>,
    #[serde(default)]
    pub children: Vec<TaxonResult>,
    #[ts(optional, type = "number")]
    pub num_descendants: Option<u64>,
    #[ts(optional)]
    pub extinct: Option<bool>,
    #[ts(optional)]
    pub descriptions: Option<Vec<TaxonDescription>>,
    #[ts(optional)]
    pub references: Option<Vec<TaxonReference>>,
    #[ts(optional)]
    pub media: Option<Vec<TaxonMedia>>,
    #[ts(optional)]
    pub gbif_url: Option<String>,
    #[ts(optional)]
    pub wikidata_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export, export_to = "bindings/")]
pub struct TaxonDetailWithCount {
    #[serde(flatten)]
    pub detail: TaxonDetail,
    pub observation_count: i64,
}

#[derive(Debug, Serialize, Deserialize, TS, ToSchema)]
#[ts(export, export_to = "bindings/")]
pub struct ValidateResponse {
    pub valid: bool,
    #[serde(rename = "matchedName")]
    #[ts(optional)]
    pub matched_name: Option<String>,
    #[ts(optional)]
    pub taxon: Option<TaxonResult>,
    #[ts(optional)]
    pub suggestions: Option<Vec<TaxonResult>>,
}

impl TaxonomyClient {
    /// A client that searches, validates and names taxa against `source`.
    /// Ids of either source are looked up in their own checklist, so links
    /// and records from before a switch keep working.
    pub fn new(source: TaxonomySource) -> Self {
        Self {
            source,
            gbif: GbifClient::new(),
            col: ColClient::new(),
        }
    }

    /// Snapshot of the inner GBIF cache (entries / hits / misses).
    #[allow(dead_code)] // exposed for future health/diagnostics endpoint
    pub fn cache_stats(&self) -> crate::taxonomy::CacheStats {
        self.gbif.cache_stats()
    }

    /// Search taxa by name. Returns `None` only on internal failure; the
    /// inner client logs and returns an empty list for empty/erroring queries
    /// so most callers can use `.unwrap_or_default()`.
    pub async fn search(&self, query: &str, limit: Option<u32>) -> Option<Vec<TaxonResult>> {
        let limit = limit.unwrap_or(10);
        Some(match self.source {
            TaxonomySource::Gbif => self.gbif.search(query, limit).await,
            TaxonomySource::Col => {
                let results = self.col.search(query, limit).await;
                futures::future::join_all(results.into_iter().map(|r| async move {
                    TaxonResult {
                        conservation_status: self
                            .gbif
                            .get_conservation_status(&r.scientific_name)
                            .await,
                        ..r
                    }
                }))
                .await
            }
        })
    }

    /// Validate a taxon name with an optional kingdom hint for
    /// disambiguation. Returns `None` if the lookup itself failed —
    /// preserved for parity with the prior HTTP client.
    pub async fn validate(
        &self,
        name: &str,
        kingdom_hint: Option<&str>,
    ) -> Option<ValidateResponse> {
        Some(match self.source {
            TaxonomySource::Gbif => self.gbif.validate(name, kingdom_hint).await,
            TaxonomySource::Col => self.col.validate(name, kingdom_hint).await,
        })
    }

    /// Get taxon detail by id: `col:<id>` from the Catalogue of Life,
    /// `gbif:NNN` or bare numeric from GBIF.
    ///
    /// With the Catalogue of Life configured, a GBIF id stands for the COL
    /// taxon of the same name and kingdom, when COL has one: records and
    /// links from before the switch then show what COL says, rather than
    /// the Backbone's reading (in which Oniscidea, the woodlice, is a snail
    /// genus). A GBIF taxon COL lacks is still shown as GBIF has it.
    pub async fn get_by_id(&self, id: &str) -> Result<Option<TaxonDetail>, TaxonomyClientError> {
        if id.starts_with("col:") {
            let detail = self.col.get_by_id(id).await?;
            return Ok(self.with_conservation_status(detail).await);
        }
        let gbif = self.gbif.get_by_id(id).await?;
        if self.source != TaxonomySource::Col {
            return Ok(gbif);
        }
        let Some(gbif) = gbif else {
            return Ok(None);
        };
        let col = self
            .col
            .get_by_exact_name(&gbif.scientific_name, gbif.kingdom.as_deref())
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(id, error = %e, "COL lookup for a GBIF taxon failed");
                None
            });
        match col {
            Some(col) => Ok(self.with_conservation_status(Some(col)).await),
            None => Ok(Some(gbif)),
        }
    }

    /// Get taxon detail by scientific name with optional kingdom hint.
    pub async fn get_by_name(
        &self,
        name: &str,
        kingdom: Option<&str>,
    ) -> Result<Option<TaxonDetail>, TaxonomyClientError> {
        match self.source {
            TaxonomySource::Gbif => Ok(self.gbif.get_by_name(name, kingdom).await?),
            TaxonomySource::Col => {
                let detail = self.col.get_by_name(name, kingdom).await?;
                Ok(self.with_conservation_status(detail).await)
            }
        }
    }

    /// Get a page of a taxon's children by scientific name with optional
    /// kingdom hint: up to `limit` of them, skipping the first `offset` in
    /// the upstream's order. An unknown or childless parent yields an empty
    /// page.
    pub async fn get_children(
        &self,
        name: &str,
        kingdom: Option<&str>,
        offset: u32,
        limit: u32,
    ) -> Result<ChildrenPage, TaxonomyClientError> {
        Ok(match self.source {
            TaxonomySource::Gbif => {
                self.gbif
                    .get_children_by_name(name, kingdom, offset, limit)
                    .await?
            }
            TaxonomySource::Col => {
                self.col
                    .get_children_by_name(name, kingdom, offset, limit)
                    .await?
            }
        })
    }

    /// COL has no conservation statuses; GBIF carries IUCN categories.
    async fn with_conservation_status(&self, detail: Option<TaxonDetail>) -> Option<TaxonDetail> {
        let mut detail = detail?;
        detail.conservation_status = self
            .gbif
            .get_conservation_status(&detail.scientific_name)
            .await;
        Some(detail)
    }
}

impl Default for TaxonomyClient {
    fn default() -> Self {
        Self::new(TaxonomySource::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live GBIF, ChecklistBank and Wikidata; run with `--ignored`.
    #[tokio::test]
    #[ignore]
    async fn under_col_a_gbif_id_shows_the_col_taxon_of_its_name() {
        // The Backbone's Oniscidea, a snail genus.
        let gbif = TaxonomyClient::new(TaxonomySource::Gbif)
            .get_by_id("gbif:6104825")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(gbif.source, "gbif");

        let col = TaxonomyClient::new(TaxonomySource::Col)
            .get_by_id("gbif:6104825")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(col.source, "col");
        assert_eq!(col.rank, "suborder");
        assert_eq!(col.order.as_deref(), Some("Isopoda"));
        assert_eq!(
            col.taxon_id.as_deref(),
            Some("https://www.catalogueoflife.org/data/taxon/7NFHZ")
        );
    }
}
