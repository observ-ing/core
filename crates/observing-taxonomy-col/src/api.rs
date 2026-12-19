//! Typed client for the ChecklistBank endpoints of the latest Catalogue of
//! Life eXtended Release (`/dataset/3LXR`), shared by the resolver upstream
//! and the appview's taxonomy client.
//!
//! - `match/nameusage`: name matching. The usage's classification is
//!   nearest-first; a synonym's starts at its accepted taxon.
//! - `nameusage/{id}`: any usage, synonyms included, with its accepted usage.
//! - `taxon/{id}`: accepted usages only, with `extinct`.
//! - `taxon/{id}/classification`: root-first, excluding the usage itself.
//! - `taxon/{id}/vernacular`, `tree/{id}/children`, `nameusage/search`.

use reqwest::{StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::fmt;
use std::time::Duration;

pub const CHECKLISTBANK_BASE_URL: &str = "https://api.checklistbank.org";

/// ChecklistBank's alias for the latest COL eXtended Release.
const COL_XR_DATASET: &str = "3LXR";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// A failed ChecklistBank request: transport, non-2xx status (other than
/// 404, which reads as "not found"), or an unexpected body.
#[derive(Debug, Clone)]
pub struct ApiError(pub String);

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChecklistBank: {}", self.0)
    }
}

impl std::error::Error for ApiError {}

/// A COL usage id: ASCII letters and digits. Anything else is never sent.
pub fn is_col_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())
}

pub struct ChecklistBank {
    http: reqwest::Client,
    dataset_url: Url,
}

impl ChecklistBank {
    pub fn new() -> Self {
        Self::with_base_url(CHECKLISTBANK_BASE_URL)
    }

    /// A client pointed at an arbitrary base URL. Production uses
    /// ChecklistBank; tests point it at a wiremock server.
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
    pub async fn match_name(
        &self,
        scientific_name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<NameMatch>, ApiError> {
        let mut url = self.url(&["match", "nameusage"]);
        url.query_pairs_mut()
            .append_pair("scientificName", scientific_name);
        if let Some(kingdom) = kingdom_hint {
            url.query_pairs_mut().append_pair("kingdom", kingdom);
        }
        self.get(url).await
    }

    /// `nameusage/{id}`: an accepted taxon or a synonym.
    pub async fn name_usage(&self, id: &str) -> Result<Option<NameUsage>, ApiError> {
        if !is_col_id(id) {
            return Ok(None);
        }
        self.get(self.url(&["nameusage", id])).await
    }

    /// `taxon/{id}`: `None` for a synonym or an unknown id.
    pub async fn taxon(&self, id: &str) -> Result<Option<Taxon>, ApiError> {
        if !is_col_id(id) {
            return Ok(None);
        }
        self.get(self.url(&["taxon", id])).await
    }

    /// Root-first ancestors of `id`, excluding it. For a synonym, they end
    /// at its accepted taxon.
    pub async fn classification(&self, id: &str) -> Result<Vec<RankedUsage>, ApiError> {
        if !is_col_id(id) {
            return Ok(vec![]);
        }
        Ok(self
            .get(self.url(&["taxon", id, "classification"]))
            .await?
            .unwrap_or_default())
    }

    /// Vernacular names of `id`, in every language.
    pub async fn vernacular_names(&self, id: &str) -> Result<Vec<VernacularName>, ApiError> {
        if !is_col_id(id) {
            return Ok(vec![]);
        }
        Ok(self
            .get(self.url(&["taxon", id, "vernacular"]))
            .await?
            .unwrap_or_default())
    }

    /// Up to `limit` direct children of `id` in the tree.
    pub async fn children(&self, id: &str, limit: u32) -> Result<Vec<TreeNode>, ApiError> {
        Ok(self.children_page(id, 0, limit).await?.0)
    }

    /// Up to `limit` direct children of `id` in the tree, skipping the first
    /// `offset`, and whether the tree has more children past them.
    pub async fn children_page(
        &self,
        id: &str,
        offset: u32,
        limit: u32,
    ) -> Result<(Vec<TreeNode>, bool), ApiError> {
        if !is_col_id(id) {
            return Ok((vec![], false));
        }
        let mut url = self.url(&["tree", id, "children"]);
        url.query_pairs_mut()
            .append_pair("offset", &offset.to_string())
            .append_pair("limit", &limit.to_string());
        let page: Option<Page<TreeNode>> = self.get(url).await?;
        Ok(page.map_or((vec![], false), |p| {
            let has_more = !p.last.unwrap_or(p.result.len() < limit as usize);
            (p.result, has_more)
        }))
    }

    /// Usages whose scientific or vernacular names have a word starting
    /// with each word of `query`, in ChecklistBank's order.
    pub async fn search(&self, query: &str, limit: u32) -> Result<Vec<SearchHit>, ApiError> {
        let mut url = self.url(&["nameusage", "search"]);
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("content", "SCIENTIFIC_NAME")
            .append_pair("content", "VERNACULAR_NAME")
            .append_pair("type", "PREFIX")
            .append_pair("limit", &limit.to_string());
        let page: Option<Page<SearchHit>> = self.get(url).await?;
        Ok(page.map(|p| p.result).unwrap_or_default())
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
    async fn get<T: DeserializeOwned>(&self, url: Url) -> Result<Option<T>, ApiError> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| ApiError(e.to_string()))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let response = response
            .error_for_status()
            .map_err(|e| ApiError(e.to_string()))?;
        response
            .json()
            .await
            .map(Some)
            .map_err(|e| ApiError(e.to_string()))
    }
}

impl Default for ChecklistBank {
    fn default() -> Self {
        Self::new()
    }
}

/// A page of results.
#[derive(Debug, Clone, Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    result: Vec<T>,
    /// Whether this is the final page.
    last: Option<bool>,
}

/// Response of `match/nameusage`.
#[derive(Debug, Clone, Deserialize)]
pub struct NameMatch {
    /// `exact`, `variant`, `canonical`, `higherrank`, `ambiguous`, `none`, …
    #[serde(rename = "type")]
    pub match_type: String,
    pub usage: Option<MatchedUsage>,
}

impl NameMatch {
    /// The usage, when it's a match for the name itself. ChecklistBank
    /// answers a name it lacks with the nearest ancestor it has
    /// (`higherrank`), which isn't one.
    pub fn direct(&self) -> Option<&MatchedUsage> {
        self.usage
            .as_ref()
            .filter(|_| self.match_type != "higherrank")
    }

    /// The ancestor ChecklistBank fell back to for a name it lacks, if any.
    pub fn higher_rank(&self) -> Option<&MatchedUsage> {
        self.usage
            .as_ref()
            .filter(|_| self.match_type == "higherrank")
    }

    /// Whether the name matched exactly, or but for authorship or
    /// spelling variants, rather than fuzzily.
    pub fn is_exact(&self) -> bool {
        matches!(self.match_type.as_str(), "exact" | "variant" | "canonical")
            && self.usage.is_some()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MatchedUsage {
    pub id: String,
    pub name: String,
    pub authorship: Option<String>,
    pub rank: Option<String>,
    pub status: Option<String>,
    /// Nearest-first: parent (or, for a synonym, accepted taxon) to root.
    #[serde(default)]
    pub classification: Vec<RankedUsage>,
}

impl MatchedUsage {
    /// The classification root-first, as the other endpoints give it.
    pub fn root_first(&self) -> Vec<RankedUsage> {
        self.classification.iter().rev().cloned().collect()
    }
}

/// One entry of a classification.
#[derive(Debug, Clone, Deserialize)]
pub struct RankedUsage {
    pub id: String,
    pub name: String,
    pub authorship: Option<String>,
    pub rank: Option<String>,
}

/// Response of `nameusage/{id}`, and the usage of a search hit.
#[derive(Debug, Clone, Deserialize)]
pub struct NameUsage {
    pub id: String,
    pub status: Option<String>,
    pub name: Name,
    /// For a synonym, its accepted usage.
    pub accepted: Option<Box<NameUsage>>,
}

impl NameUsage {
    pub fn is_synonym(&self) -> bool {
        matches!(
            self.status.as_deref(),
            Some("synonym" | "ambiguous synonym" | "misapplied")
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Name {
    pub scientific_name: String,
    pub authorship: Option<String>,
    pub rank: Option<String>,
}

/// Response of `taxon/{id}`.
#[derive(Debug, Clone, Deserialize)]
pub struct Taxon {
    pub id: String,
    pub status: Option<String>,
    pub extinct: Option<bool>,
    pub name: Name,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VernacularName {
    pub name: String,
    /// ISO 639-3, e.g. `eng`.
    pub language: Option<String>,
}

/// An entry of `tree/{id}/children`.
#[derive(Debug, Clone, Deserialize)]
pub struct TreeNode {
    pub id: String,
    pub name: String,
    pub authorship: Option<String>,
    pub rank: Option<String>,
    pub status: Option<String>,
}

/// An entry of `nameusage/search`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: String,
    /// Root-first, ending in the usage itself (a synonym's ends in its
    /// accepted taxon, then itself).
    #[serde(default)]
    pub classification: Vec<RankedUsage>,
    pub usage: NameUsage,
    #[serde(default)]
    pub vernacular_names: Vec<VernacularName>,
}
