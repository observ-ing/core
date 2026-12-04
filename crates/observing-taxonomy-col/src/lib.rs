//! [`TaxonomyUpstream`] backed by the Catalogue of Life eXtended Release
//! (COL XR), the checklist gbif.org now shows, through ChecklistBank's API.
//!
//! COL XR has taxa the GBIF Backbone lacks (the woodlouse suborder
//! Oniscidea, `7NFHZ`, is a snail genus in the Backbone). Its usage ids are
//! short alphanumeric strings, stored as `col:<id>` [`TaxonKey`]s, and written
//! to records as [`col_taxon_uri`]s.
//!
//! Like the GBIF upstream, a match becomes one [`TaxonRow`] for the target
//! plus one per ancestor in its classification, each carrying the
//! denormalized kingdom…species names and keys of the ranks above it. COL
//! classifications include ranks the `taxa` columns don't (domain,
//! subphylum, suborder, …); those ancestors still get rows, and still
//! chain through `parent_key`, but fill no rank column.
//!
//! Endpoints, all under `/dataset/3LXR` (the latest COL XR):
//! - `match/nameusage?scientificName=…&kingdom=…`: name matching, with the
//!   target's classification nearest-first. A synonym's classification
//!   starts at its accepted taxon, and its `parentId` is that taxon.
//! - `nameusage/{id}` + `taxon/{id}/classification`: lookup by id. The
//!   classification is root-first and excludes the usage itself.

use chrono::Utc;
use observing_db::taxa::TaxonRow;
use observing_db::taxon_key::{self, TaxonKey};
pub use observing_db::taxon_uri::col_taxon_uri;
use observing_db::taxonomy_resolver::{ResolveError, TaxonomyUpstream, UpstreamMatch};
use reqwest::{StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

pub const CHECKLISTBANK_BASE_URL: &str = "https://api.checklistbank.org";

/// ChecklistBank's alias for the latest COL eXtended Release.
const COL_XR_DATASET: &str = "3LXR";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The ranks `taxa` denormalizes into columns.
const RANK_COLUMNS: [&str; 7] = [
    "kingdom", "phylum", "class", "order", "family", "genus", "species",
];

/// Production [`TaxonomyUpstream`] over ChecklistBank's COL XR dataset.
pub struct ColUpstream {
    http: reqwest::Client,
    dataset_url: Url,
}

impl ColUpstream {
    pub fn new() -> Self {
        Self::with_base_url(CHECKLISTBANK_BASE_URL)
    }

    /// Construct an upstream pointed at an arbitrary base URL. Production
    /// uses ChecklistBank; tests point it at a wiremock server.
    pub fn with_base_url(base_url: &str) -> Self {
        let dataset_url = Url::parse(&format!(
            "{}/dataset/{COL_XR_DATASET}/",
            base_url.trim_end_matches('/')
        ))
        .expect("ChecklistBank base URL is a valid URL");
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!(
                "observing-taxonomy-col/",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .expect("reqwest client builds");
        Self { http, dataset_url }
    }

    /// `match/nameusage` for a name, with an optional kingdom hint.
    async fn request_match(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<NameMatch>, ResolveError> {
        let mut url = self.url(&["match", "nameusage"]);
        url.query_pairs_mut()
            .append_pair("scientificName", scientific_name);
        if let Some(kingdom) = kingdom_hint {
            url.query_pairs_mut().append_pair("kingdom", kingdom);
        }
        self.get(url).await
    }

    /// The dataset URL with `segments` appended, each percent-encoded.
    fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.dataset_url.clone();
        url.path_segments_mut()
            .expect("dataset URL has a path")
            .pop_if_empty()
            .extend(segments);
        url
    }

    /// GET `url` as JSON. `Ok(None)` on 404.
    async fn get<T: DeserializeOwned>(&self, url: Url) -> Result<Option<T>, ResolveError> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| ResolveError::Upstream(e.to_string()))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let response = response
            .error_for_status()
            .map_err(|e| ResolveError::Upstream(e.to_string()))?;
        response
            .json()
            .await
            .map(Some)
            .map_err(|e| ResolveError::Upstream(e.to_string()))
    }
}

impl Default for ColUpstream {
    fn default() -> Self {
        Self::new()
    }
}

impl TaxonomyUpstream for ColUpstream {
    fn source(&self) -> &'static str {
        taxon_key::COL
    }

    async fn match_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<UpstreamMatch>, ResolveError> {
        let m = self.request_match(scientific_name, kingdom_hint).await?;
        Ok(m.and_then(direct_match))
    }

    async fn match_name_fallback(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<UpstreamMatch>, ResolveError> {
        let m = self.request_match(scientific_name, kingdom_hint).await?;
        Ok(m.and_then(higher_rank_fallback))
    }

    async fn get_by_key(
        &self,
        taxon_key: &TaxonKey,
    ) -> Result<Option<UpstreamMatch>, ResolveError> {
        let Some(id) = taxon_key.as_col().filter(|id| is_col_id(id)) else {
            return Ok(None);
        };
        let Some(usage) = self.get::<NameUsage>(self.url(&["nameusage", id])).await? else {
            return Ok(None);
        };
        let classification: Vec<RankedUsage> = self
            .get(self.url(&["taxon", id, "classification"]))
            .await?
            .unwrap_or_default();
        Ok(Some(build_upstream_match(
            &Usage {
                id: &usage.id,
                name: &usage.name.scientific_name,
                authorship: usage.name.authorship.as_deref(),
                rank: usage.name.rank.as_deref(),
                status: usage.status.as_deref(),
            },
            &classification,
        )))
    }
}

/// A COL usage id: ASCII letters and digits.
fn is_col_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Response of `match/nameusage`.
#[derive(Debug, Clone, Deserialize)]
struct NameMatch {
    /// `exact`, `variant`, `canonical`, `higherrank`, `ambiguous`, `none`, …
    #[serde(rename = "type")]
    match_type: String,
    usage: Option<MatchedUsage>,
}

#[derive(Debug, Clone, Deserialize)]
struct MatchedUsage {
    id: String,
    name: String,
    authorship: Option<String>,
    rank: Option<String>,
    status: Option<String>,
    /// Nearest-first: parent (or, for a synonym, accepted taxon) to root.
    #[serde(default)]
    classification: Vec<RankedUsage>,
}

/// One entry of a classification.
#[derive(Debug, Clone, Deserialize)]
struct RankedUsage {
    id: String,
    name: String,
    authorship: Option<String>,
    rank: Option<String>,
}

/// Response of `nameusage/{id}`.
#[derive(Debug, Clone, Deserialize)]
struct NameUsage {
    id: String,
    status: Option<String>,
    name: Name,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Name {
    scientific_name: String,
    authorship: Option<String>,
    rank: Option<String>,
}

/// The fields of a usage the rows need, whichever endpoint it came from.
struct Usage<'a> {
    id: &'a str,
    name: &'a str,
    authorship: Option<&'a str>,
    rank: Option<&'a str>,
    status: Option<&'a str>,
}

impl<'a> From<&'a MatchedUsage> for Usage<'a> {
    fn from(u: &'a MatchedUsage) -> Self {
        Usage {
            id: &u.id,
            name: &u.name,
            authorship: u.authorship.as_deref(),
            rank: u.rank.as_deref(),
            status: u.status.as_deref(),
        }
    }
}

/// A match for the name itself. ChecklistBank answers a name it lacks with
/// the nearest ancestor it has (`higherrank`), which isn't one.
fn direct_match(m: NameMatch) -> Option<UpstreamMatch> {
    if m.match_type == "higherrank" {
        return None;
    }
    from_match(m)
}

/// The ancestor ChecklistBank fell back to for a name it lacks, if it did.
fn higher_rank_fallback(m: NameMatch) -> Option<UpstreamMatch> {
    if m.match_type != "higherrank" {
        return None;
    }
    from_match(m)
}

fn from_match(m: NameMatch) -> Option<UpstreamMatch> {
    let usage = m.usage?;
    let root_first: Vec<RankedUsage> = usage.classification.iter().rev().cloned().collect();
    Some(build_upstream_match(&Usage::from(&usage), &root_first))
}

/// Rows for `target` and its root-first `classification`.
fn build_upstream_match(target: &Usage<'_>, classification: &[RankedUsage]) -> UpstreamMatch {
    // ranks[rank] = (name, key) for each rank column filled so far.
    let mut ranks: HashMap<&'static str, (String, TaxonKey)> = HashMap::new();
    let mut rows = Vec::with_capacity(classification.len() + 1);
    let mut parent_key: Option<TaxonKey> = None;

    for ancestor in classification {
        let key = TaxonKey::col(&ancestor.id);
        let rank = normalize_rank(ancestor.rank.as_deref());
        record_rank(&mut ranks, &rank, &ancestor.name, &key);
        rows.push(row(
            key.clone(),
            &ancestor.name,
            ancestor.authorship.as_deref(),
            rank,
            "ACCEPTED",
            Some(key.clone()),
            parent_key.take(),
            &ranks,
        ));
        parent_key = Some(key);
    }

    let target_key = TaxonKey::col(target.id);
    let rank = normalize_rank(target.rank);
    let status = normalize_status(target.status);
    let accepted_taxon_key = match status {
        // The classification of a synonym ends at its accepted taxon.
        "SYNONYM" | "MISAPPLIED" => parent_key.clone(),
        _ => Some(target_key.clone()),
    };
    // An accepted target fills its own rank column; a synonym's columns
    // describe the accepted taxon it points at.
    if accepted_taxon_key.as_ref() == Some(&target_key) {
        record_rank(&mut ranks, &rank, target.name, &target_key);
    }
    rows.push(row(
        target_key.clone(),
        target.name,
        target.authorship,
        rank,
        status,
        accepted_taxon_key,
        parent_key,
        &ranks,
    ));

    UpstreamMatch { target_key, rows }
}

fn record_rank(
    ranks: &mut HashMap<&'static str, (String, TaxonKey)>,
    rank: &str,
    name: &str,
    key: &TaxonKey,
) {
    if let Some(column) = RANK_COLUMNS.iter().find(|c| **c == rank) {
        ranks.insert(column, (name.to_string(), key.clone()));
    }
}

fn normalize_rank(rank: Option<&str>) -> String {
    rank.map(str::to_lowercase)
        .unwrap_or_else(|| "unranked".to_string())
}

/// COL's taxonomic status as the `taxa.status` vocabulary the GBIF rows use.
fn normalize_status(status: Option<&str>) -> &'static str {
    match status {
        Some("synonym" | "ambiguous synonym") => "SYNONYM",
        Some("misapplied") => "MISAPPLIED",
        Some("accepted") | None => "ACCEPTED",
        // "provisionally accepted", "bare name", anything newer.
        Some(_) => "DOUBTFUL",
    }
}

#[allow(clippy::too_many_arguments)]
fn row(
    taxon_key: TaxonKey,
    scientific_name: &str,
    authorship: Option<&str>,
    rank: String,
    status: &str,
    accepted_taxon_key: Option<TaxonKey>,
    parent_key: Option<TaxonKey>,
    ranks: &HashMap<&'static str, (String, TaxonKey)>,
) -> TaxonRow {
    let name = |r: &str| ranks.get(r).map(|(n, _)| n.clone());
    let key = |r: &str| ranks.get(r).map(|(_, k)| k.clone());
    TaxonRow {
        taxon_key,
        scientific_name: scientific_name.to_string(),
        authorship: authorship.map(str::to_string),
        rank,
        status: status.to_string(),
        accepted_taxon_key,
        parent_key,
        kingdom: name("kingdom"),
        kingdom_key: key("kingdom"),
        phylum: name("phylum"),
        phylum_key: key("phylum"),
        class: name("class"),
        class_key: key("class"),
        order_: name("order"),
        order_key: key("order"),
        family: name("family"),
        family_key: key("family"),
        genus: name("genus"),
        genus_key: key("genus"),
        species: name("species"),
        species_key: key("species"),
        vernacular_name: None,
        extinct: None,
        fetched_at: Utc::now(),
        source: taxon_key::COL.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(json: &str) -> NameMatch {
        serde_json::from_str(json).unwrap()
    }

    fn target(m: &UpstreamMatch) -> &TaxonRow {
        m.rows.iter().find(|r| r.taxon_key == m.target_key).unwrap()
    }

    fn col(id: &str) -> Option<TaxonKey> {
        Some(TaxonKey::col(id))
    }

    #[test]
    fn a_suborder_missing_from_the_backbone_matches_with_its_ancestry() {
        let m = direct_match(fixture(include_str!(
            "../fixtures/match_oniscidea_animalia.json"
        )))
        .expect("a match");

        assert_eq!(m.target_key, TaxonKey::col("7NFHZ"));
        let t = target(&m);
        assert_eq!(t.scientific_name, "Oniscidea");
        assert_eq!(t.authorship.as_deref(), Some("Latreille, 1802"));
        assert_eq!(t.rank, "suborder");
        assert_eq!(t.status, "ACCEPTED");
        assert_eq!(t.accepted_taxon_key, col("7NFHZ"));
        assert_eq!(t.parent_key, col("B8TXF")); // Isopoda
        assert_eq!(t.kingdom.as_deref(), Some("Animalia"));
        assert_eq!(t.phylum.as_deref(), Some("Arthropoda"));
        assert_eq!(t.class.as_deref(), Some("Malacostraca"));
        assert_eq!(t.order_.as_deref(), Some("Isopoda"));
        assert_eq!(t.order_key, col("B8TXF"));
        assert_eq!(t.family, None);
        assert_eq!(t.source, "col");

        // Root-first, ending in the target, each row chained to the last.
        let names: Vec<&str> = m.rows.iter().map(|r| r.scientific_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Eukaryota",
                "Animalia",
                "Arthropoda",
                "Crustacea",
                "Malacostraca",
                "Isopoda",
                "Oniscidea"
            ]
        );
        assert_eq!(m.rows[0].parent_key, None);
        for pair in m.rows.windows(2) {
            assert_eq!(pair[1].parent_key.as_ref(), Some(&pair[0].taxon_key));
        }
        // An ancestor knows the ranks above it, but not those below.
        let arthropoda = &m.rows[2];
        assert_eq!(arthropoda.phylum.as_deref(), Some("Arthropoda"));
        assert_eq!(arthropoda.class, None);
    }

    #[test]
    fn a_synonym_points_at_its_accepted_taxon() {
        let m = direct_match(fixture(include_str!(
            "../fixtures/match_felis_concolor.json"
        )))
        .expect("a match");

        let t = target(&m);
        assert_eq!(t.taxon_key, TaxonKey::col("3DXV5"));
        assert_eq!(t.scientific_name, "Felis concolor");
        assert_eq!(t.status, "SYNONYM");
        assert_eq!(t.accepted_taxon_key, col("4QHKG")); // Puma concolor
        assert_eq!(t.parent_key, col("4QHKG"));
        // Its rank columns are the accepted species'.
        assert_eq!(t.species.as_deref(), Some("Puma concolor"));
        assert_eq!(t.genus.as_deref(), Some("Puma"));
        assert_eq!(t.family.as_deref(), Some("Felidae"));
    }

    #[test]
    fn a_higher_rank_answer_is_only_a_fallback() {
        let json = include_str!("../fixtures/match_quercus_alba_fakeusvar_plantae.json");
        assert!(direct_match(fixture(json)).is_none());

        let m = higher_rank_fallback(fixture(json)).expect("a fallback");
        let t = target(&m);
        assert_eq!(t.scientific_name, "Quercus alba");
        assert_eq!(t.rank, "species");
        assert_eq!(t.species.as_deref(), Some("Quercus alba"));
        assert_eq!(t.genus.as_deref(), Some("Quercus"));
    }

    #[test]
    fn a_direct_match_is_not_a_fallback() {
        let json = include_str!("../fixtures/match_oniscidea_animalia.json");
        assert!(higher_rank_fallback(fixture(json)).is_none());
    }

    #[test]
    fn ambiguous_and_unknown_names_match_nothing() {
        for json in [
            include_str!("../fixtures/match_anisoptera.json"),
            include_str!("../fixtures/match_nonexistens_fakeii.json"),
        ] {
            assert!(direct_match(fixture(json)).is_none());
            assert!(higher_rank_fallback(fixture(json)).is_none());
        }
    }

    #[test]
    fn statuses_map_to_the_taxa_vocabulary() {
        assert_eq!(normalize_status(Some("accepted")), "ACCEPTED");
        assert_eq!(normalize_status(Some("provisionally accepted")), "DOUBTFUL");
        assert_eq!(normalize_status(Some("synonym")), "SYNONYM");
        assert_eq!(normalize_status(Some("ambiguous synonym")), "SYNONYM");
        assert_eq!(normalize_status(Some("misapplied")), "MISAPPLIED");
        assert_eq!(normalize_status(Some("bare name")), "DOUBTFUL");
    }

    mod get_by_key {
        use super::*;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        async fn mock(server: &MockServer, at: &str, body: &str) {
            let body: serde_json::Value = serde_json::from_str(body).unwrap();
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(server)
                .await;
        }

        #[tokio::test]
        async fn looks_up_a_usage_and_its_classification() {
            let server = MockServer::start().await;
            mock(
                &server,
                "/dataset/3LXR/nameusage/7NFHZ",
                include_str!("../fixtures/nameusage_7NFHZ.json"),
            )
            .await;
            mock(
                &server,
                "/dataset/3LXR/taxon/7NFHZ/classification",
                include_str!("../fixtures/classification_7NFHZ.json"),
            )
            .await;

            let upstream = ColUpstream::with_base_url(&server.uri());
            let m = upstream
                .get_by_key(&TaxonKey::col("7NFHZ"))
                .await
                .unwrap()
                .expect("a usage");

            // Same rows as the name match gives.
            let by_name = direct_match(fixture(include_str!(
                "../fixtures/match_oniscidea_animalia.json"
            )))
            .unwrap();
            let keys = |m: &UpstreamMatch| -> Vec<TaxonKey> {
                m.rows.iter().map(|r| r.taxon_key.clone()).collect()
            };
            assert_eq!(keys(&m), keys(&by_name));
            assert_eq!(target(&m).order_.as_deref(), Some("Isopoda"));
        }

        #[tokio::test]
        async fn looks_up_a_synonym() {
            let server = MockServer::start().await;
            mock(
                &server,
                "/dataset/3LXR/nameusage/3DXV5",
                include_str!("../fixtures/nameusage_3DXV5.json"),
            )
            .await;
            mock(
                &server,
                "/dataset/3LXR/taxon/3DXV5/classification",
                include_str!("../fixtures/classification_3DXV5.json"),
            )
            .await;

            let upstream = ColUpstream::with_base_url(&server.uri());
            let m = upstream
                .get_by_key(&TaxonKey::col("3DXV5"))
                .await
                .unwrap()
                .expect("a usage");

            let t = target(&m);
            assert_eq!(t.scientific_name, "Felis concolor");
            assert_eq!(t.status, "SYNONYM");
            assert_eq!(t.accepted_taxon_key, col("4QHKG"));
        }

        #[tokio::test]
        async fn an_unknown_id_is_no_match() {
            let server = MockServer::start().await;
            let upstream = ColUpstream::with_base_url(&server.uri());
            let m = upstream.get_by_key(&TaxonKey::col("ZZZZZ")).await.unwrap();
            assert!(m.is_none());
        }

        #[tokio::test]
        async fn other_sources_and_malformed_ids_are_not_looked_up() {
            let server = MockServer::start().await;
            let upstream = ColUpstream::with_base_url(&server.uri());
            for key in [TaxonKey::gbif(2880791), TaxonKey::col("../x")] {
                assert!(upstream.get_by_key(&key).await.unwrap().is_none());
            }
            assert!(server.received_requests().await.unwrap().is_empty());
        }

        #[tokio::test]
        async fn server_errors_surface_as_upstream_errors() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(503))
                .mount(&server)
                .await;
            let upstream = ColUpstream::with_base_url(&server.uri());
            let err = upstream.match_name("Oniscidea", None).await.unwrap_err();
            assert!(matches!(err, ResolveError::Upstream(_)));
        }

        /// Against the live API: `cargo test -p observing-taxonomy-col -- --ignored`.
        #[tokio::test]
        #[ignore = "calls api.checklistbank.org"]
        async fn live_oniscidea_is_the_woodlouse_suborder() {
            let upstream = ColUpstream::new();
            let by_name = upstream
                .match_name("Oniscidea", Some("Animalia"))
                .await
                .unwrap()
                .expect("a match");
            assert_eq!(by_name.target_key, TaxonKey::col("7NFHZ"));
            assert_eq!(target(&by_name).order_.as_deref(), Some("Isopoda"));

            let by_key = upstream
                .get_by_key(&TaxonKey::col("7NFHZ"))
                .await
                .unwrap()
                .expect("a usage");
            assert_eq!(target(&by_key).rank, "suborder");
        }

        #[tokio::test]
        async fn sends_the_name_and_kingdom() {
            use wiremock::matchers::query_param;
            let server = MockServer::start().await;
            let body: serde_json::Value =
                serde_json::from_str(include_str!("../fixtures/match_oniscidea_animalia.json"))
                    .unwrap();
            Mock::given(method("GET"))
                .and(path("/dataset/3LXR/match/nameusage"))
                .and(query_param("scientificName", "Oniscidea"))
                .and(query_param("kingdom", "Animalia"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .expect(1)
                .mount(&server)
                .await;
            let upstream = ColUpstream::with_base_url(&server.uri());
            let m = upstream
                .match_name("Oniscidea", Some("Animalia"))
                .await
                .unwrap()
                .expect("a match");
            assert_eq!(m.target_key, TaxonKey::col("7NFHZ"));
        }
    }
}
