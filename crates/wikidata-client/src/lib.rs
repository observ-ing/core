//! Wikidata client for biodiversity lookups: taxon images and entity URLs via
//! external identifiers (e.g. GBIF taxon ids).
//!
//! A thin domain layer over [`sparql_client`], pinned to Wikidata's public
//! query service. For raw SPARQL against arbitrary endpoints, use
//! [`sparql_client::SparqlClient`] directly.
//!
//! # Example
//!
//! ```no_run
//! use wikidata_client::WikidataClient;
//!
//! # async fn example() {
//! let client = WikidataClient::new();
//!
//! // Fetch images for GBIF taxon IDs (property P846).
//! let images = client.get_images_by_property("P846", &["2480528", "5219243"], 100).await;
//! # }
//! ```

use serde::Deserialize;
use sparql_client::{escape_literal, SparqlClient};
use std::collections::HashMap;
use tracing::warn;

// Re-export the shared SPARQL types so callers don't need a direct dependency
// on `sparql-client` for the values these methods return.
pub use sparql_client::{Error, SparqlBinding, SparqlValue};

const WIKIDATA_ENDPOINT: &str = "https://query.wikidata.org/sparql";
const DEFAULT_USER_AGENT: &str = "wikidata-client/0.1 (Rust; https://github.com/observ-ing/core)";

/// Client for querying Wikidata's SPARQL endpoint for biodiversity data.
pub struct WikidataClient {
    client: SparqlClient,
}

impl WikidataClient {
    /// Create a new client with a default user agent.
    pub fn new() -> Self {
        Self::with_user_agent(DEFAULT_USER_AGENT)
    }

    /// Create a new client with a custom user agent.
    ///
    /// Wikidata's query service requires a meaningful user agent — requests
    /// with generic agents may be throttled or blocked.
    pub fn with_user_agent(user_agent: &str) -> Self {
        Self {
            client: SparqlClient::with_user_agent(WIKIDATA_ENDPOINT, user_agent),
        }
    }

    /// Execute a raw SELECT-style SPARQL query against Wikidata.
    pub async fn sparql_query(&self, query: &str) -> Result<Vec<SparqlBinding>, Error> {
        self.client.sparql_query(query).await
    }

    /// Fetch Wikidata entity URLs for items matching external IDs on a given property.
    ///
    /// For example, to find Wikidata items by GBIF taxon ID (property P846):
    /// ```no_run
    /// # use wikidata_client::WikidataClient;
    /// # async fn example() {
    /// let client = WikidataClient::new();
    /// let entities = client.get_entities_by_property("P846", &["2480528"]).await;
    /// // Returns: {"2480528": "https://www.wikidata.org/wiki/Q158746"}
    /// # }
    /// ```
    pub async fn get_entities_by_property(
        &self,
        property: &str,
        ids: &[&str],
    ) -> HashMap<String, String> {
        if ids.is_empty() || !is_property_id(property) {
            return HashMap::new();
        }

        let values: String = ids
            .iter()
            .map(|id| format!("\"{}\"", escape_literal(id)))
            .collect::<Vec<_>>()
            .join(" ");

        let query = format!(
            r"SELECT ?external_id ?item WHERE {{
    VALUES ?external_id {{ {values} }} .
    ?item wdt:{property} ?external_id .
}}",
        );

        /// One `(external_id, item)` row; both are always bound by the query.
        #[derive(Deserialize)]
        struct Row {
            external_id: String,
            item: String,
        }

        let rows: Vec<Row> = match self.client.query_into(&query).await {
            Ok(r) => r,
            Err(e) => {
                warn!(error = ?e, "Wikidata entity lookup failed");
                return HashMap::new();
            }
        };

        rows.into_iter()
            .map(|row| {
                let url = row.item.replace(
                    "http://www.wikidata.org/entity/",
                    "https://www.wikidata.org/wiki/",
                );
                (row.external_id, url)
            })
            .collect()
    }

    /// Cross-walk an external taxon identifier to a GBIF backbone usage key.
    ///
    /// Finds the Wikidata item carrying `external_id` on `source_property`
    /// (e.g. `P3151` for iNaturalist taxon id) and reads its GBIF ID
    /// (`P846`). Returns `None` if no item matches, the item has no GBIF ID,
    /// the GBIF ID isn't an integer, or the query fails.
    pub async fn gbif_key_for(&self, source_property: &str, external_id: &str) -> Option<i64> {
        if !is_property_id(source_property) {
            return None;
        }
        let query = format!(
            r#"SELECT ?gbif WHERE {{
    ?item wdt:{source_property} "{}" .
    ?item wdt:P846 ?gbif .
}} LIMIT 1"#,
            escape_literal(external_id),
        );
        self.first_gbif_key(&query).await
    }

    /// Cross-walk a Wikidata entity id (e.g. `Q158746`) to a GBIF backbone
    /// usage key by reading its GBIF ID (`P846`). Returns `None` on a
    /// non-Q-id, a missing/ non-integer GBIF ID, or a query failure.
    pub async fn gbif_key_for_entity(&self, qid: &str) -> Option<i64> {
        // `qid` is interpolated unquoted as `wd:{qid}`, so guard against
        // anything that isn't a bare item id before it reaches the query.
        let is_qid = matches!(qid.strip_prefix('Q'), Some(d)
            if !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
        if !is_qid {
            return None;
        }
        let query = format!(
            r#"SELECT ?gbif WHERE {{
    wd:{qid} wdt:P846 ?gbif .
}} LIMIT 1"#,
        );
        self.first_gbif_key(&query).await
    }

    /// Run a SPARQL query whose first binding exposes a `?gbif` literal and
    /// parse it as a GBIF usage key.
    async fn first_gbif_key(&self, query: &str) -> Option<i64> {
        let bindings = match self.client.sparql_query(query).await {
            Ok(b) => b,
            Err(e) => {
                warn!(error = ?e, "Wikidata GBIF cross-walk failed");
                return None;
            }
        };
        bindings
            .first()
            .and_then(|b| b.get("gbif"))
            .and_then(|v| v.as_i64())
    }

    /// Fetch images (Wikidata property P18) for items matching external IDs.
    ///
    /// Returns a map of external ID to Wikimedia Commons thumbnail URL, with the
    /// thumbnail rendered at `thumbnail_width` pixels.
    ///
    /// For example, to get images for GBIF taxon IDs:
    /// ```no_run
    /// # use wikidata_client::WikidataClient;
    /// # async fn example() {
    /// let client = WikidataClient::new();
    /// let images = client.get_images_by_property("P846", &["2480528", "5219243"], 100).await;
    /// // Returns: {"2480528": "http://commons.wikimedia.org/...?width=100"}
    /// # }
    /// ```
    pub async fn get_images_by_property(
        &self,
        property: &str,
        ids: &[&str],
        thumbnail_width: u32,
    ) -> HashMap<String, String> {
        if ids.is_empty() || !is_property_id(property) {
            return HashMap::new();
        }

        let values: String = ids
            .iter()
            .map(|id| format!("\"{}\"", escape_literal(id)))
            .collect::<Vec<_>>()
            .join(" ");

        let query = format!(
            r"SELECT ?external_id (SAMPLE(?image) AS ?image) WHERE {{
    VALUES ?external_id {{ {values} }} .
    ?item wdt:{property} ?external_id .
    OPTIONAL {{ ?item wdt:P18 ?image }} .
}} GROUP BY ?external_id",
        );

        /// One result row. `image` is `OPTIONAL` in the query, so it may be
        /// unbound — `Option` maps an absent variable to `None`.
        #[derive(Deserialize)]
        struct Row {
            external_id: String,
            image: Option<String>,
        }

        let rows: Vec<Row> = match self.client.query_into(&query).await {
            Ok(r) => r,
            Err(e) => {
                warn!(error = ?e, "Wikidata image lookup failed");
                return HashMap::new();
            }
        };

        rows.into_iter()
            .filter_map(|row| {
                let image = row.image?;
                Some((row.external_id, to_thumbnail_url(&image, thumbnail_width)))
            })
            .collect()
    }

    /// Fetch the taxon items matching external IDs on `property`, with their
    /// entity URL, English label, taxon name (P225), English common names
    /// (P1843) and an image (P18) as a thumbnail `thumbnail_width` wide.
    ///
    /// Keyed by external ID. When several items carry the same ID, the first
    /// returned wins.
    pub async fn get_taxa_by_property(
        &self,
        property: &str,
        ids: &[&str],
        thumbnail_width: u32,
    ) -> HashMap<String, TaxonEntity> {
        if ids.is_empty() || !is_property_id(property) {
            return HashMap::new();
        }

        let values: String = ids
            .iter()
            .map(|id| format!("\"{}\"", escape_literal(id)))
            .collect::<Vec<_>>()
            .join(" ");

        let query = format!(
            r#"SELECT ?external_id ?item ?itemLabel ?taxon_name (SAMPLE(?image) AS ?image)
       (GROUP_CONCAT(DISTINCT ?common; separator="{COMMON_NAME_SEPARATOR}") AS ?common_names) WHERE {{
    VALUES ?external_id {{ {values} }} .
    ?item wdt:{property} ?external_id .
    OPTIONAL {{ ?item wdt:P225 ?taxon_name }} .
    OPTIONAL {{ ?item wdt:P18 ?image }} .
    OPTIONAL {{ ?item wdt:P1843 ?common . FILTER(LANG(?common) = "en") }} .
    SERVICE wikibase:label {{ bd:serviceParam wikibase:language "en". }}
}} GROUP BY ?external_id ?item ?itemLabel ?taxon_name"#,
        );

        /// One row per item. Everything but the ID and item is `OPTIONAL`.
        #[derive(Deserialize)]
        struct Row {
            external_id: String,
            item: String,
            #[serde(rename = "itemLabel")]
            item_label: Option<String>,
            taxon_name: Option<String>,
            image: Option<String>,
            common_names: Option<String>,
        }

        let rows: Vec<Row> = match self.client.query_into(&query).await {
            Ok(r) => r,
            Err(e) => {
                warn!(error = ?e, "Wikidata taxon lookup failed");
                return HashMap::new();
            }
        };

        let mut taxa = HashMap::new();
        for row in rows {
            let entity_url = row.item.replace(
                "http://www.wikidata.org/entity/",
                "https://www.wikidata.org/wiki/",
            );
            let qid = entity_url
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string();
            // Without an English label the service echoes the QID.
            let label = row.item_label.filter(|l| *l != qid);
            let common_names = row
                .common_names
                .map(|names| {
                    names
                        .split(COMMON_NAME_SEPARATOR)
                        .filter(|n| !n.trim().is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            taxa.entry(row.external_id).or_insert(TaxonEntity {
                entity_url,
                label,
                taxon_name: row.taxon_name,
                common_names,
                image: row.image.map(|i| to_thumbnail_url(&i, thumbnail_width)),
            });
        }
        taxa
    }
}

/// Joins a taxon's common names in one SPARQL result.
const COMMON_NAME_SEPARATOR: char = '|';

/// A taxon item from [`WikidataClient::get_taxa_by_property`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxonEntity {
    /// e.g. `https://www.wikidata.org/wiki/Q35255`.
    pub entity_url: String,
    /// English label, which for a well-known taxon is usually its common
    /// name ("cougar") and otherwise its scientific name.
    pub label: Option<String>,
    /// Taxon name (P225).
    pub taxon_name: Option<String>,
    /// English common names (P1843), in no particular order.
    pub common_names: Vec<String>,
    /// Thumbnail of the item's image (P18).
    pub image: Option<String>,
}

impl TaxonEntity {
    /// The English common name: the label when it isn't just the taxon name,
    /// else the alphabetically first P1843 name. Capitalized, since Wikidata
    /// labels are lowercase ("cougar").
    pub fn common_name(&self) -> Option<String> {
        let label = self.label.as_deref().filter(|label| {
            self.taxon_name
                .as_deref()
                .is_none_or(|name| !label.eq_ignore_ascii_case(name))
        });
        let name = label.map(str::to_string).or_else(|| {
            self.common_names
                .iter()
                .min_by_key(|n| n.to_lowercase())
                .cloned()
        })?;
        let mut chars = name.chars();
        let first = chars.next()?;
        Some(first.to_uppercase().chain(chars).collect())
    }
}

impl Default for WikidataClient {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether `p` is a bare Wikidata property id (`P` followed by digits).
///
/// Property ids are interpolated unquoted as `wdt:{p}`, so they must be
/// validated rather than escaped.
fn is_property_id(p: &str) -> bool {
    matches!(p.strip_prefix('P'), Some(d) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Convert a Wikimedia Commons `Special:FilePath` URL to a thumbnail URL.
///
/// Wikidata's P18 values are `http://` URLs; they're upgraded to `https://`
/// so the frontend never loads a mixed-content image (which its CSP's
/// `img-src https:` would block).
///
/// ```
/// use wikidata_client::to_thumbnail_url;
///
/// let url = "http://commons.wikimedia.org/wiki/Special:FilePath/Quercus_robur.jpg";
/// assert_eq!(
///     to_thumbnail_url(url, 200),
///     "https://commons.wikimedia.org/wiki/Special:FilePath/Quercus_robur.jpg?width=200"
/// );
///
/// let other = "https://example.com/image.jpg";
/// assert_eq!(to_thumbnail_url(other, 200), other);
/// ```
pub fn to_thumbnail_url(file_url: &str, width: u32) -> String {
    if !file_url.contains("Special:FilePath/") {
        return file_url.to_string();
    }
    let file_url = match file_url.strip_prefix("http://commons.wikimedia.org/") {
        Some(rest) => format!("https://commons.wikimedia.org/{rest}"),
        None => file_url.to_string(),
    };
    format!("{file_url}?width={width}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thumbnail_url_with_filepath() {
        let url = "http://commons.wikimedia.org/wiki/Special:FilePath/Quercus_robur.jpg";
        assert_eq!(
            to_thumbnail_url(url, 100),
            "https://commons.wikimedia.org/wiki/Special:FilePath/Quercus_robur.jpg?width=100"
        );
    }

    #[test]
    fn test_thumbnail_url_without_filepath() {
        let url = "https://example.com/image.jpg";
        assert_eq!(to_thumbnail_url(url, 100), url);
    }

    #[test]
    fn test_thumbnail_url_custom_width() {
        let url = "http://commons.wikimedia.org/wiki/Special:FilePath/Example.png";
        assert_eq!(
            to_thumbnail_url(url, 300),
            "https://commons.wikimedia.org/wiki/Special:FilePath/Example.png?width=300"
        );
    }

    #[test]
    fn test_is_property_id() {
        assert!(is_property_id("P846"));
        assert!(is_property_id("P1"));
        assert!(!is_property_id("P"));
        assert!(!is_property_id("846"));
        assert!(!is_property_id("Q846"));
        assert!(!is_property_id("P846; DROP"));
        assert!(!is_property_id(""));
    }

    fn entity(label: Option<&str>, taxon_name: Option<&str>, common: &[&str]) -> TaxonEntity {
        TaxonEntity {
            entity_url: "https://www.wikidata.org/wiki/Q1".into(),
            label: label.map(str::to_string),
            taxon_name: taxon_name.map(str::to_string),
            common_names: common.iter().map(|n| n.to_string()).collect(),
            image: None,
        }
    }

    #[test]
    fn a_common_label_is_the_common_name() {
        let cougar = entity(
            Some("cougar"),
            Some("Puma concolor"),
            &["puma", "mountain lion"],
        );
        assert_eq!(cougar.common_name().as_deref(), Some("Cougar"));
    }

    #[test]
    fn a_scientific_label_defers_to_the_common_names() {
        let woodlice = entity(
            Some("Oniscidea"),
            Some("Oniscidea"),
            &["woodlice", "sow bug"],
        );
        assert_eq!(woodlice.common_name().as_deref(), Some("Sow bug"));
        let oak = entity(
            Some("Quercus agrifolia"),
            Some("Quercus agrifolia"),
            &["Coast Live Oak"],
        );
        assert_eq!(oak.common_name().as_deref(), Some("Coast Live Oak"));
    }

    #[test]
    fn no_common_name_without_one() {
        assert_eq!(
            entity(Some("Bermudella"), Some("Bermudella"), &[]).common_name(),
            None
        );
        assert_eq!(entity(None, None, &[]).common_name(), None);
    }

    /// Against the live endpoint: `cargo test -p wikidata-client -- --ignored`.
    #[tokio::test]
    #[ignore = "calls query.wikidata.org"]
    async fn live_taxa_by_catalogue_of_life_id() {
        let client = WikidataClient::new();
        let taxa = client
            .get_taxa_by_property("P10585", &["4QHKG", "7NFHZ"], 200)
            .await;
        let cougar = &taxa["4QHKG"];
        assert_eq!(cougar.common_name().as_deref(), Some("Cougar"));
        assert!(cougar
            .image
            .as_deref()
            .is_some_and(|i| i.ends_with("?width=200")));
        assert!(taxa["7NFHZ"].common_name().is_some());
    }
}
