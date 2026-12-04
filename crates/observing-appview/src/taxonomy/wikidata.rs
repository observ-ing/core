//! Wikidata integration for taxon images, common names and entity lookups,
//! via GBIF taxon IDs (P846) or Catalogue of Life IDs (P10585).
//!
//! Thin wrapper around `wikidata_client`.

use std::collections::HashMap;
use wikidata_client::{TaxonEntity, WikidataClient as Client};

/// Client for fetching taxon data from Wikidata using GBIF taxon IDs (property P846).
pub struct WikidataClient {
    client: Client,
}

impl WikidataClient {
    pub fn new() -> Self {
        Self {
            client: Client::with_user_agent("Observing/1.0 (https://observ.ing; taxonomy service)"),
        }
    }

    /// Fetch images for multiple taxa by their GBIF taxon IDs.
    /// Returns a map of gbif_key -> thumbnail URL rendered at `thumbnail_width` pixels.
    pub async fn get_images_for_keys(
        &self,
        keys: &[u64],
        thumbnail_width: u32,
    ) -> HashMap<u64, String> {
        let string_keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        let str_keys: Vec<&str> = string_keys.iter().map(|s| s.as_str()).collect();

        let results = self
            .client
            .get_images_by_property("P846", &str_keys, thumbnail_width)
            .await;

        results
            .into_iter()
            .filter_map(|(k, v)| k.parse::<u64>().ok().map(|id| (id, v)))
            .collect()
    }

    /// Wikidata's items for Catalogue of Life taxon ids (P10585), by id,
    /// with images rendered at `thumbnail_width` pixels.
    pub async fn get_taxa_for_col_ids(
        &self,
        ids: &[&str],
        thumbnail_width: u32,
    ) -> HashMap<String, TaxonEntity> {
        self.client
            .get_taxa_by_property("P10585", ids, thumbnail_width)
            .await
    }

    /// Get the Wikidata entity URL for a GBIF taxon ID.
    /// Returns e.g. `"https://www.wikidata.org/wiki/Q12345"`.
    pub async fn get_entity_url(&self, gbif_key: u64) -> Option<String> {
        let key_str = gbif_key.to_string();
        let results = self
            .client
            .get_entities_by_property("P846", &[key_str.as_str()])
            .await;
        results.into_values().next()
    }
}

impl Default for WikidataClient {
    fn default() -> Self {
        Self::new()
    }
}
