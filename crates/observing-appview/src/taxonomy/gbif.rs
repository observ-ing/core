//! GBIF-based taxonomy client with caching.
//!
//! Wraps the generated `gbif::checklistbank::Client` (from rust-gbif) with
//! an appview-shaped facade: 404→`Ok(None)`, an [`IucnCategory`] enum + parser,
//! a [`GbifError`] alias for the generated progenitor error, conversion to the
//! TS-bound [`TaxonResult`]/[`TaxonDetail`] shapes, and a moka cache.

use crate::taxonomy::wikidata::WikidataClient;
use crate::taxonomy_client::{
    ChildrenPage, ConservationStatus, TaxonAncestor, TaxonDescription, TaxonDetail, TaxonMedia,
    TaxonReference, TaxonResult, ValidateResponse,
};
use gbif::checklistbank::{
    types::{
        DiagnosticsMatchType, NameUsage, NameUsageMatch, NameUsageMediaObject,
        NameUsageSearchResult, RankedName, Status, Usage, VernacularName,
    },
    Client as GbifChecklistbankClient, Error as GbifClientError,
};
use gbif::Uuid;
use moka::future::Cache;
use observing_taxonomy_gbif::{is_higher_rank_fallback, sole_accepted_alternative};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tracing::warn;

/// Base URL for the GBIF web services. The OpenAPI spec paths already include
/// the `/v1/` and `/v2/` prefixes, so we point the client at the host root.
const GBIF_BASE_URL: &str = "https://api.gbif.org";

/// GBIF Backbone Taxonomy dataset key. Used as a `datasetKey` filter to
/// restrict species/search results to authoritative backbone entries.
static BACKBONE_DATASET_KEY: std::sync::LazyLock<Uuid> = std::sync::LazyLock::new(|| {
    Uuid::parse_str("d7dddbf4-2cf0-4f39-9b2a-bb099caae36c")
        .expect("BACKBONE_DATASET_KEY is a valid UUID literal")
});

/// Errors returned from the GBIF resolver. Wraps the generated client's
/// progenitor error so call sites can keep the existing `?` / `From` plumbing.
#[derive(Debug)]
pub struct GbifError(Box<GbifClientError<()>>);

impl std::fmt::Display for GbifError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GBIF error: {}", self.0)
    }
}

impl std::error::Error for GbifError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

impl From<GbifClientError<()>> for GbifError {
    fn from(e: GbifClientError<()>) -> Self {
        Self(Box::new(e))
    }
}

/// Defines [`IucnCategory`] and its IUCN Red List code mapping from a single
/// source of truth, so the variant list, `FromStr` parser, and `Display`
/// formatter can never drift out of sync.
macro_rules! iucn_categories {
    ($( $(#[doc = $doc:literal])* $variant:ident => $code:literal ),+ $(,)?) => {
        /// IUCN Red List conservation status categories.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum IucnCategory {
            $( $(#[doc = $doc])* $variant, )+
        }

        impl IucnCategory {
            /// This category's IUCN Red List code (e.g. `"EX"`).
            pub fn as_code(self) -> &'static str {
                match self {
                    $( Self::$variant => $code, )+
                }
            }
        }

        impl std::str::FromStr for IucnCategory {
            type Err = ();
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $( $code => Ok(Self::$variant), )+
                    _ => Err(()),
                }
            }
        }

        impl std::fmt::Display for IucnCategory {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_code())
            }
        }
    };
}

iucn_categories! {
    /// Extinct
    Ex => "EX",
    /// Extinct in the Wild
    Ew => "EW",
    /// Critically Endangered
    Cr => "CR",
    /// Endangered
    En => "EN",
    /// Vulnerable
    Vu => "VU",
    /// Near Threatened
    Nt => "NT",
    /// Least Concern
    Lc => "LC",
    /// Data Deficient
    Dd => "DD",
    /// Not Evaluated
    Ne => "NE",
}

/// Walk a v2 match's additional_status entries, find one tagged with the
/// IUCN dataset, and parse its status_code into [`IucnCategory`].
fn extract_iucn_status(m: &NameUsageMatch) -> Option<IucnCategory> {
    m.additional_status
        .iter()
        .find(|s| s.dataset_alias.as_deref() == Some("IUCN"))?
        .status_code
        .as_deref()?
        .parse()
        .ok()
}

/// Convert any of the generated rank enums (which serialize to uppercase
/// labels like "KINGDOM") into a plain `String`. Round-tripping through
/// serde_json keeps us from duplicating the enum's serde rename map.
fn rank_to_string<R: serde::Serialize>(rank: &R) -> Option<String> {
    serde_json::to_value(rank)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
}

/// Build a stable GBIF species URI for a backbone usage key. This is the
/// value stored as Darwin Core dwc:taxonID on records, and the same shape the
/// ingester parses back out (`https://www.gbif.org/species/{key}`).
fn gbif_taxon_uri(key: u64) -> String {
    format!("https://www.gbif.org/species/{key}")
}

/// Build a path-based taxon identifier: "{kingdom}/{name}", or just
/// "{name}" for kingdom-rank taxa.
pub(super) fn build_taxon_path(scientific_name: &str, rank: &str, kingdom: Option<&str>) -> String {
    if rank.eq_ignore_ascii_case("kingdom") {
        return scientific_name.to_string();
    }
    match kingdom {
        Some(k) => format!("{k}/{scientific_name}"),
        None => scientific_name.to_string(),
    }
}

/// Taxonomy client that wraps the GBIF API with caching and app-specific
/// type conversion.
pub struct GbifClient {
    api: GbifChecklistbankClient,
    wikidata: WikidataClient,
    cache: Cache<String, CachedValue>,
    hits: AtomicU64,
    misses: AtomicU64,
}

#[derive(Clone)]
enum CachedValue {
    SearchResults(Vec<TaxonResult>),
    TaxonDetail(Box<TaxonDetail>),
    Children(ChildrenPage),
    Match(Option<Box<NameUsageMatch>>),
}

impl GbifClient {
    const CACHE_TTL_MINS: u64 = 30;

    pub fn new() -> Self {
        Self::with_base_url(GBIF_BASE_URL)
    }

    /// Construct a client pointed at an arbitrary base URL. Production uses
    /// the GBIF host; tests point it at a wiremock server.
    pub fn with_base_url(base_url: &str) -> Self {
        Self {
            api: GbifChecklistbankClient::new(base_url),
            wikidata: WikidataClient::new(),
            cache: Cache::builder()
                .max_capacity(10_000)
                .time_to_live(Duration::from_secs(Self::CACHE_TTL_MINS * 60))
                .build(),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    #[allow(dead_code)] // exposed for future health/diagnostics endpoint
    pub fn cache_stats(&self) -> CacheStats {
        CacheStats {
            entries: self.cache.entry_count(),
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }

    // ---------- low-level wrappers around the generated client ----------

    /// v2 `/species/match` with just the scientific name + optional kingdom
    /// hint. Returns `Ok(None)` on lookup failure or empty match.
    ///
    /// Cached: same shared moka cache used by `get_by_id` / `search` /
    /// `get_children`. Concurrent identical lookups for the same
    /// (name, kingdom) pair that land within the TTL share one upstream
    /// call instead of each hitting GBIF, which avoids serving
    /// inconsistent results when GBIF's `/species/match` flaps (#269).
    /// Errors are not cached so transient upstream failures stay transient.
    async fn match_name_raw(
        &self,
        name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<NameUsageMatch>, GbifError> {
        let cache_key = format!(
            "match:{}:{}",
            name.to_lowercase(),
            kingdom_hint.unwrap_or(""),
        );
        if let Some(CachedValue::Match(cached)) = self.cache.get(&cache_key).await {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(cached.map(|b| *b));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);

        // Drop empty matches (parity with the old hand-written client).
        let resolved = self
            .request_match(name, kingdom_hint, None)
            .await?
            .filter(|m| m.usage.is_some());
        self.cache
            .insert(
                cache_key,
                CachedValue::Match(resolved.clone().map(Box::new)),
            )
            .await;
        Ok(resolved)
    }

    /// The match for the taxon `name` names: GBIF's own match, unless GBIF
    /// fell back to an ancestor, in which case the name's one accepted
    /// reading among the verbose alternatives (see
    /// [`sole_accepted_alternative`]). `Ok(None)` when there is neither.
    ///
    /// Cached like [`Self::match_name_raw`]. Only the pick is kept, not the
    /// verbose response, whose alternatives can run to dozens of usages.
    async fn match_taxon_name(
        &self,
        name: &str,
        kingdom_hint: Option<&str>,
    ) -> Result<Option<NameUsageMatch>, GbifError> {
        let Some(m) = self.match_name_raw(name, kingdom_hint).await? else {
            return Ok(None);
        };
        if !is_higher_rank_fallback(&m, name) {
            return Ok(Some(m));
        }

        let cache_key = format!(
            "homonym:{}:{}",
            name.to_lowercase(),
            kingdom_hint.unwrap_or(""),
        );
        if let Some(CachedValue::Match(cached)) = self.cache.get(&cache_key).await {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(cached.map(|b| *b));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);

        let pick = self
            .request_match(name, kingdom_hint, Some(true))
            .await?
            .and_then(|verbose| sole_accepted_alternative(verbose, name, kingdom_hint));
        self.cache
            .insert(cache_key, CachedValue::Match(pick.clone().map(Box::new)))
            .await;
        Ok(pick)
    }

    /// Uncached v2 `/species/match` by name. Returns `Ok(None)` on 404.
    async fn request_match(
        &self,
        name: &str,
        kingdom_hint: Option<&str>,
        verbose: Option<bool>,
    ) -> Result<Option<NameUsageMatch>, GbifError> {
        // Order matches the generated signature (26 positional args).
        let result = self
            .api
            .match_names(
                None,         //  1 class
                None,         //  2 exclude
                None,         //  3 family
                None,         //  4 generic_name
                None,         //  5 genus
                None,         //  6 infraspecific_epithet
                kingdom_hint, //  7 kingdom
                None,         //  8 order
                None,         //  9 phylum
                Some(name),   // 10 scientific_name
                None,         // 11 scientific_name_authorship
                None,         // 12 scientific_name_id
                None,         // 13 species
                None,         // 14 specific_epithet
                None,         // 15 strict
                None,         // 16 subfamily
                None,         // 17 subgenus
                None,         // 18 subtribe
                None,         // 19 superfamily
                None,         // 20 taxon_concept_id
                None,         // 21 taxon_id
                None,         // 22 taxon_rank
                None,         // 23 tribe
                None,         // 24 usage_key
                None,         // 25 verbatim_taxon_rank
                verbose,      // 26 verbose
            )
            .await;

        match result {
            Ok(rv) => Ok(Some(rv.into_inner())),
            Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// v1 `/species/{key}`. Returns `Ok(None)` on 404.
    async fn get_name_usage(&self, key: i32) -> Result<Option<NameUsage>, GbifError> {
        match self.api.get_name_usage(key, None).await {
            Ok(rv) => Ok(Some(rv.into_inner())),
            Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// v1 `/species/{key}/vernacularNames`. Returns `Ok(vec![])` on 404.
    ///
    /// Asks for GBIF's maximum page size in a single request. GBIF lists
    /// entries with no `preferred` value first, so the flagged ones
    /// `pick_vernacular` wants are often past the first 100; 1000 covers the
    /// whole list for every taxon we've looked at without an unbounded
    /// number of requests.
    async fn get_name_usage_vernacular_names(
        &self,
        key: i32,
    ) -> Result<Vec<VernacularName>, GbifError> {
        match self
            .api
            .get_name_usage_vernacular_names(key, Some(1000), None)
            .await
        {
            Ok(rv) => Ok(rv.into_inner().results),
            Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok(vec![]),
            Err(e) => Err(e.into()),
        }
    }

    /// v1 `/species/{key}/children`, and whether there are more past this
    /// page. Returns an empty last page on 404.
    async fn get_name_usage_children(
        &self,
        key: i32,
        offset: i32,
        limit: i32,
    ) -> Result<(Vec<NameUsage>, bool), GbifError> {
        match self
            .api
            .get_name_usage_children(key, Some(limit), Some(offset), None)
            .await
        {
            Ok(rv) => {
                let page = rv.into_inner();
                let has_more = !page
                    .end_of_records
                    .unwrap_or(page.results.len() < limit as usize);
                Ok((page.results, has_more))
            }
            Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok((vec![], false)),
            Err(e) => Err(e.into()),
        }
    }

    /// v1 species search restricted to the GBIF Backbone Taxonomy.
    async fn search_backbone(
        &self,
        query: &str,
        limit: i32,
    ) -> Result<Vec<NameUsageSearchResult>, GbifError> {
        let res = self
            .api
            .search_names(
                None,                         //  1 constituent_key
                Some(&*BACKBONE_DATASET_KEY), //  2 dataset_key
                None,                         //  3 facet
                None,                         //  4 facet_limit
                None,                         //  5 facet_mincount
                None,                         //  6 facet_multiselect
                None,                         //  7 facet_offset
                None,                         //  8 habitat
                None,                         //  9 higher_taxon_key
                None,                         // 10 hl
                None,                         // 11 is_extinct
                None,                         // 12 issue
                Some(limit),                  // 13 limit
                None,                         // 14 name_type
                None,                         // 15 nomenclatural_status
                None,                         // 16 offset
                None,                         // 17 origin
                Some(query),                  // 18 q
                None,                         // 19 rank
                None,                         // 20 status
                None,                         // 21 threat
            )
            .await?;
        Ok(res.into_inner().results)
    }

    // ---------- public, app-shaped surface ----------

    /// Search for taxa matching a query.
    pub async fn search(&self, query: &str, limit: u32) -> Vec<TaxonResult> {
        let cache_key = format!("search:{}:{}", query.to_lowercase(), limit);

        if let Some(CachedValue::SearchResults(results)) = self.cache.get(&cache_key).await {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return results;
        }
        self.misses.fetch_add(1, Ordering::Relaxed);

        let results = self.search_gbif(query, limit).await;
        self.cache
            .insert(cache_key, CachedValue::SearchResults(results.clone()))
            .await;
        results
    }

    /// Validate a scientific name. `kingdom_hint` is forwarded to GBIF's
    /// match endpoint to disambiguate names shared across kingdoms (e.g.
    /// genus-level names like "Pinus") — without a hint a non-EXACT result
    /// can leave us with `taxon: None` and no kingdom for the caller to
    /// store.
    pub async fn validate(&self, name: &str, kingdom_hint: Option<&str>) -> ValidateResponse {
        let gbif_match = match self.match_name_raw(name, kingdom_hint).await {
            Ok(Some(m)) => m,
            _ => {
                return ValidateResponse {
                    valid: false,
                    matched_name: None,
                    taxon: None,
                    suggestions: Some(vec![]),
                };
            }
        };

        let Some(usage) = &gbif_match.usage else {
            return ValidateResponse {
                valid: false,
                matched_name: None,
                taxon: None,
                suggestions: Some(vec![]),
            };
        };

        let is_exact = gbif_match
            .diagnostics
            .as_ref()
            .and_then(|d| d.match_type.as_ref())
            == Some(&DiagnosticsMatchType::Exact);

        let taxon = self.gbif_v2_to_taxon(
            usage,
            &gbif_match.additional_status,
            &gbif_match.classification,
        );

        if is_exact {
            ValidateResponse {
                valid: true,
                matched_name: usage.canonical_name.clone().or_else(|| usage.name.clone()),
                taxon: Some(taxon),
                suggestions: None,
            }
        } else {
            ValidateResponse {
                valid: false,
                matched_name: None,
                taxon: None,
                suggestions: Some(vec![taxon]),
            }
        }
    }

    /// Get detailed taxon information by GBIF ID.
    pub async fn get_by_id(&self, taxon_id: &str) -> Result<Option<TaxonDetail>, GbifError> {
        let numeric_id = taxon_id.strip_prefix("gbif:").unwrap_or(taxon_id);
        let cache_key = format!("detail:{}", numeric_id);

        if let Some(CachedValue::TaxonDetail(detail)) = self.cache.get(&cache_key).await {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(*detail));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);

        let key: i32 = match numeric_id.parse() {
            Ok(k) => k,
            Err(_) => return Ok(None),
        };

        let data = match self.get_name_usage(key).await? {
            Some(d) => d,
            None => return Ok(None),
        };

        // Fetch children, descriptions, references, media, Wikidata URL,
        // Wikidata's primary image (P18), and conservation status in parallel.
        let key_u64 = key as u64;
        let key_slice = [key_u64];
        let status_name = data
            .canonical_name
            .as_deref()
            .unwrap_or(data.scientific_name.as_str());
        let (
            children,
            descriptions,
            references,
            media,
            vernacular_names,
            wikidata_url,
            wikidata_images,
            conservation_status,
        ) = tokio::join!(
            self.get_children(taxon_id, 0, 20),
            async {
                match self
                    .api
                    .get_name_usage_descriptions(key, Some(5), None)
                    .await
                {
                    Ok(rv) => Ok(rv.into_inner().results),
                    Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok(vec![]),
                    Err(e) => Err(GbifError::from(e)),
                }
            },
            async {
                match self
                    .api
                    .get_name_usage_references(key, Some(10), None)
                    .await
                {
                    Ok(rv) => Ok(rv.into_inner().results),
                    Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok(vec![]),
                    Err(e) => Err(GbifError::from(e)),
                }
            },
            async {
                match self.api.get_name_usage_media(key, Some(10), None).await {
                    Ok(rv) => Ok(rv.into_inner().results),
                    Err(e) if e.status() == Some(reqwest::StatusCode::NOT_FOUND) => Ok(vec![]),
                    Err(e) => Err(GbifError::from(e)),
                }
            },
            // The v1 `/species/{key}` scalar `vernacularName` is unreliable
            // (it can surface a non-preferred name, e.g. "Red Maple" for
            // Acer saccharinum). Fetch the full vernacular list so we can
            // apply the same preference logic as the search path.
            self.get_name_usage_vernacular_names(key),
            self.wikidata.get_entity_url(key_u64),
            self.wikidata.get_images_for_keys(&key_slice, 600),
            self.get_conservation_status(status_name),
        );

        let children = children.unwrap_or_default().children;
        let descriptions: Vec<TaxonDescription> = descriptions
            .unwrap_or_default()
            .into_iter()
            .filter_map(|d| {
                d.description.map(|desc| TaxonDescription {
                    description: desc,
                    r#type: d.type_,
                    source: d.source,
                })
            })
            .collect();
        let references: Vec<TaxonReference> = references
            .unwrap_or_default()
            .into_iter()
            .map(|r| TaxonReference {
                citation: r.citation,
                doi: r.doi,
                link: r.link,
            })
            .collect();
        let media: Vec<TaxonMedia> = media
            .unwrap_or_default()
            .into_iter()
            .map(|m: NameUsageMediaObject| TaxonMedia {
                r#type: rank_to_string(&m.type_).unwrap_or_else(|| "StillImage".to_string()),
                url: m.identifier,
                title: m.title,
                description: m.description,
                source: m.source,
                creator: m.creator,
                license: m.license,
            })
            .collect();

        // Build ancestors from individual key fields
        let ancestors = self.build_ancestors(&data, numeric_id);

        let resolved_name: &str = data
            .canonical_name
            .as_deref()
            .unwrap_or(data.scientific_name.as_str());
        let resolved_rank = data
            .rank
            .as_ref()
            .and_then(rank_to_string)
            .map(|r| r.to_lowercase())
            .unwrap_or_else(|| "unknown".to_string());

        // Prefer Wikidata's primary image (P18); fall back to the first GBIF
        // media item when Wikidata has no image for this taxon.
        let photo_url = wikidata_images
            .get(&key_u64)
            .cloned()
            .or_else(|| media.first().map(|m| m.url.clone()));

        // Prefer the best entry from the full vernacular list; fall back to the
        // v1 scalar when the list is empty or the request failed.
        let common_name =
            pick_vernacular(&vernacular_names.unwrap_or_default()).or(data.vernacular_name);

        let taxon_detail = TaxonDetail {
            id: build_taxon_path(resolved_name, &resolved_rank, data.kingdom.as_deref()),
            taxon_id: Some(gbif_taxon_uri(data.key as u64)),
            scientific_name: resolved_name.to_string(),
            common_name,
            photo_url,
            rank: resolved_rank,
            kingdom: data.kingdom,
            phylum: data.phylum,
            class: data.class,
            order: data.order,
            family: data.family,
            genus: data.genus,
            species: data.species,
            source: "gbif".to_string(),
            conservation_status,
            description: None,
            wikidata_id: None,
            ancestors,
            children,
            num_descendants: data.num_descendants.map(|n| n as u64),
            extinct: None,
            descriptions: if descriptions.is_empty() {
                None
            } else {
                Some(descriptions)
            },
            references: if references.is_empty() {
                None
            } else {
                Some(references)
            },
            media: if media.is_empty() { None } else { Some(media) },
            gbif_url: Some(format!("https://www.gbif.org/species/{}", data.key)),
            wikidata_url,
        };

        self.cache
            .insert(
                cache_key,
                CachedValue::TaxonDetail(Box::new(taxon_detail.clone())),
            )
            .await;
        Ok(Some(taxon_detail))
    }

    /// Get detailed taxon information by scientific name.
    pub async fn get_by_name(
        &self,
        scientific_name: &str,
        kingdom: Option<&str>,
    ) -> Result<Option<TaxonDetail>, GbifError> {
        let gbif_match = self.match_taxon_name(scientific_name, kingdom).await?;

        let usage_key = gbif_match
            .as_ref()
            .and_then(|m| m.usage.as_ref())
            .and_then(|u| u.key.as_deref())
            .and_then(|s| s.parse::<i64>().ok());

        if let Some(key) = usage_key {
            self.get_by_id(&format!("gbif:{}", key)).await
        } else {
            Ok(None)
        }
    }

    /// Get a page of children taxa for a parent taxon by name, resolving to
    /// a GBIF key first.
    pub async fn get_children_by_name(
        &self,
        scientific_name: &str,
        kingdom: Option<&str>,
        offset: u32,
        limit: u32,
    ) -> Result<ChildrenPage, GbifError> {
        let gbif_match = self.match_taxon_name(scientific_name, kingdom).await?;

        let usage_key = gbif_match
            .as_ref()
            .and_then(|m| m.usage.as_ref())
            .and_then(|u| u.key.as_deref())
            .and_then(|s| s.parse::<i64>().ok());

        if let Some(key) = usage_key {
            self.get_children(&format!("gbif:{}", key), offset, limit)
                .await
        } else {
            Ok(ChildrenPage::default())
        }
    }

    /// Get a page of children taxa for a parent taxon.
    pub async fn get_children(
        &self,
        taxon_id: &str,
        offset: u32,
        limit: u32,
    ) -> Result<ChildrenPage, GbifError> {
        let numeric_id = taxon_id.strip_prefix("gbif:").unwrap_or(taxon_id);
        let cache_key = format!("children:{numeric_id}:{offset}:{limit}");

        if let Some(CachedValue::Children(page)) = self.cache.get(&cache_key).await {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(page);
        }
        self.misses.fetch_add(1, Ordering::Relaxed);

        let key: i32 = match numeric_id.parse() {
            Ok(k) => k,
            Err(_) => return Ok(ChildrenPage::default()),
        };

        let (data, has_more) = self
            .get_name_usage_children(
                key,
                i32::try_from(offset).unwrap_or(i32::MAX),
                i32::try_from(limit).unwrap_or(i32::MAX),
            )
            .await?;
        let mut seen = std::collections::HashSet::new();
        let page = ChildrenPage {
            children: data
                .iter()
                .map(|item| self.gbif_to_taxon(item))
                .filter(|t| seen.insert(t.scientific_name.clone()))
                .collect(),
            has_more,
        };

        self.cache
            .insert(cache_key, CachedValue::Children(page.clone()))
            .await;
        Ok(page)
    }

    /// Get conservation status for a taxon by matching its name.
    pub(crate) async fn get_conservation_status(&self, name: &str) -> Option<ConservationStatus> {
        let gbif_match = self.match_name_raw(name, None).await.ok()??;
        let category = extract_iucn_status(&gbif_match)?;
        Some(ConservationStatus {
            category: category.as_code().to_owned(),
            source: "IUCN".to_string(),
        })
    }

    /// Search GBIF and enrich with conservation status and photos.
    ///
    /// Uses the full-text search endpoint over the GBIF Backbone Taxonomy
    /// only, so results have authoritative taxonomic status.
    async fn search_gbif(&self, query: &str, limit: u32) -> Vec<TaxonResult> {
        let basic_results = match self.search_backbone_taxa(query, limit).await {
            Ok(r) => r,
            Err(e) => {
                warn!(query = %query, error = ?e, "GBIF search failed");
                return vec![];
            }
        };

        // Extract GBIF keys for Wikidata image lookup.
        let keys: Vec<u64> = basic_results.iter().filter_map(|(_, key)| *key).collect();

        // Fetch photos from Wikidata in a single batched SPARQL query.
        let photos = self.wikidata.get_images_for_keys(&keys, 100).await;

        let enriched_futures = basic_results.into_iter().map(|(result, key)| {
            let photo_url = key.and_then(|k| photos.get(&k).cloned());
            async move {
                let conservation_status =
                    self.get_conservation_status(&result.scientific_name).await;
                TaxonResult {
                    conservation_status,
                    photo_url,
                    ..result
                }
            }
        });

        futures::future::join_all(enriched_futures).await
    }

    /// Backbone search results as taxa, each with its GBIF key, with
    /// synonyms resolved and the results ranked (#1026).
    ///
    /// A synonym whose accepted taxon is already in the results is dropped.
    /// Otherwise the accepted taxon takes the synonym's place, unless an
    /// earlier synonym already brought it in, in which case this one is
    /// dropped too, so no taxon is listed twice. A synonym whose accepted
    /// taxon GBIF can't return stays as it is. When a taxon's best-matching
    /// synonym matches the query better than its own names do, that synonym
    /// becomes its `matched_synonym`, so a search for "Eriobotrya japonica"
    /// can say why *Rhaphiolepis bibas* came back.
    ///
    /// GBIF's relevance order counts matches in authorship and descriptions,
    /// so "mallard" puts a snail described by Mallard & Robin first. Results
    /// are re-ranked by [`NameMatch`] against their scientific and common
    /// names, counting the names of any synonym a taxon stands in for, and
    /// within that infraspecific taxa come after the rest. The sort is
    /// stable, so GBIF's order breaks ties.
    async fn search_backbone_taxa(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<(TaxonResult, Option<u64>)>, GbifError> {
        let data = self.search_backbone(query, limit as i32).await?;

        let mut listed: HashSet<i32> = data
            .iter()
            .filter(|item| item.accepted_key.is_none())
            .filter_map(|item| item.key)
            .collect();
        // Best-matching synonym of each accepted taxon, by the accepted
        // taxon's key, whether it was dropped or replaced. GBIF's order
        // breaks ties.
        let mut best_synonym: HashMap<u64, (NameMatch, &str)> = HashMap::new();
        let mut slots: Vec<(&NameUsageSearchResult, Option<i32>, NameMatch)> = Vec::new();
        for item in &data {
            let item_match = NameMatch::of(query, search_result_names(item));
            if let Some(accepted) = item.accepted_key {
                let name = item
                    .canonical_name
                    .as_deref()
                    .or(item.scientific_name.as_deref())
                    .unwrap_or("");
                best_synonym
                    .entry(accepted as u64)
                    .and_modify(|best| {
                        if item_match < best.0 {
                            *best = (item_match, name);
                        }
                    })
                    .or_insert((item_match, name));
            }
            match item.accepted_key {
                Some(accepted) if !listed.insert(accepted) => {}
                accepted => slots.push((item, accepted, item_match)),
            }
        }

        let resolved = slots
            .into_iter()
            .map(|(item, accepted, item_match)| async move {
                let accepted_usage = match accepted {
                    Some(key) => match self.get_name_usage(key).await {
                        Ok(usage) => usage,
                        Err(e) => {
                            warn!(key, error = ?e, "GBIF accepted usage lookup failed");
                            None
                        }
                    },
                    None => None,
                };
                match accepted_usage {
                    Some(usage) => (
                        self.gbif_to_taxon(&usage),
                        Some(usage.key as u64),
                        NameMatch::of(query, name_usage_names(&usage)),
                    ),
                    None => (
                        self.search_result_to_taxon(item),
                        item.key.map(|k| k as u64),
                        item_match,
                    ),
                }
            });
        let mut ranked: Vec<_> = futures::future::join_all(resolved)
            .await
            .into_iter()
            .map(|(taxon, key, own_match)| {
                let synonym = key.and_then(|k| best_synonym.get(&k));
                let name_match = synonym.map_or(own_match, |(m, _)| own_match.min(*m));
                let matched_synonym = synonym
                    .filter(|(m, _)| *m < own_match)
                    .map(|(_, name)| name.to_string());
                (
                    TaxonResult {
                        matched_synonym,
                        ..taxon
                    },
                    key,
                    name_match,
                )
            })
            .collect();
        ranked.sort_by_key(|(taxon, _, name_match)| {
            (*name_match, is_infraspecific_rank(&taxon.rank))
        });
        Ok(ranked
            .into_iter()
            .map(|(taxon, key, _)| (taxon, key))
            .collect())
    }

    /// Build ancestors from a v1 NameUsage's denormalised taxonomy fields.
    fn build_ancestors(&self, data: &NameUsage, numeric_id: &str) -> Vec<TaxonAncestor> {
        let mut ancestors = Vec::new();
        let rank_fields = [
            ("kingdom", data.kingdom_key, data.kingdom.as_deref()),
            ("phylum", data.phylum_key, data.phylum.as_deref()),
            ("class", data.class_key, data.class.as_deref()),
            ("order", data.order_key, data.order.as_deref()),
            ("family", data.family_key, data.family.as_deref()),
            ("genus", data.genus_key, data.genus.as_deref()),
            ("species", data.species_key, data.species.as_deref()),
        ];

        for (rank, key, name) in rank_fields {
            if let (Some(k), Some(n)) = (key, name) {
                if k.to_string() != numeric_id {
                    let kingdom_for_path = if rank == "kingdom" {
                        None
                    } else {
                        data.kingdom.as_deref()
                    };
                    ancestors.push(TaxonAncestor {
                        id: build_taxon_path(n, rank, kingdom_for_path),
                        name: n.to_string(),
                        rank: rank.to_string(),
                    });
                }
            }
        }

        ancestors
    }

    /// Convert a v1 NameUsage (children endpoint) into a TaxonResult.
    fn gbif_to_taxon(&self, item: &NameUsage) -> TaxonResult {
        let name = item
            .canonical_name
            .as_deref()
            .unwrap_or(item.scientific_name.as_str());
        let rank = item
            .rank
            .as_ref()
            .and_then(rank_to_string)
            .map(|r| r.to_lowercase())
            .unwrap_or_else(|| "unknown".to_string());

        TaxonResult {
            id: build_taxon_path(name, &rank, item.kingdom.as_deref()),
            taxon_id: Some(gbif_taxon_uri(item.key as u64)),
            scientific_name: name.to_string(),
            common_name: item.vernacular_name.clone(),
            photo_url: None,
            rank,
            kingdom: item.kingdom.clone(),
            phylum: item.phylum.clone(),
            class: item.class.clone(),
            order: item.order.clone(),
            family: item.family.clone(),
            genus: item.genus.clone(),
            species: item.species.clone(),
            source: "gbif".to_string(),
            conservation_status: None,
            matched_synonym: None,
        }
    }

    /// Convert a v1 NameUsageSearchResult into a TaxonResult.
    ///
    /// Picks the vernacular name with [`pick_vernacular`]. Search results
    /// carry neither `preferred` nor `source` on their vernacular entries, so
    /// here that comes down to the most-listed English name, and it can
    /// differ from the name `get_by_id` picks for the same taxon.
    fn search_result_to_taxon(&self, item: &NameUsageSearchResult) -> TaxonResult {
        let name = item
            .canonical_name
            .as_deref()
            .or(item.scientific_name.as_deref())
            .unwrap_or("");
        let rank = item
            .rank
            .as_ref()
            .and_then(rank_to_string)
            .map(|r| r.to_lowercase())
            .unwrap_or_else(|| "unknown".to_string());

        let common_name = pick_vernacular_name(item);

        TaxonResult {
            id: build_taxon_path(name, &rank, item.kingdom.as_deref()),
            taxon_id: item.key.map(|k| gbif_taxon_uri(k as u64)),
            scientific_name: name.to_string(),
            common_name,
            photo_url: None,
            rank,
            kingdom: item.kingdom.clone(),
            phylum: item.phylum.clone(),
            class: item.class.clone(),
            order: item.order.clone(),
            family: item.family.clone(),
            genus: item.genus.clone(),
            species: item.species.clone(),
            source: "gbif".to_string(),
            conservation_status: None,
            matched_synonym: None,
        }
    }

    /// Convert a v2 match (Usage + classification + additional_status) into
    /// a TaxonResult.
    fn gbif_v2_to_taxon(
        &self,
        usage: &Usage,
        additional_status: &[Status],
        classification: &[RankedName],
    ) -> TaxonResult {
        // IUCN conservation status, if present.
        let conservation_status = additional_status.iter().find_map(|s| {
            if s.dataset_alias.as_deref() == Some("IUCN") {
                s.status_code
                    .as_deref()
                    .and_then(|code| code.parse::<IucnCategory>().ok())
                    .map(|category| ConservationStatus {
                        category: category.as_code().to_owned(),
                        source: "IUCN".to_string(),
                    })
            } else {
                None
            }
        });

        // Build a rank → name map from the classification array.
        let mut classification_by_rank = std::collections::HashMap::new();
        for item in classification {
            if let (Some(rank), Some(name)) = (
                item.rank.as_ref().and_then(rank_to_string),
                item.name.as_deref(),
            ) {
                classification_by_rank.insert(rank.to_uppercase(), name.to_string());
            }
        }

        let resolved_name = usage
            .canonical_name
            .as_deref()
            .or(usage.name.as_deref())
            .unwrap_or("");
        let resolved_rank = usage
            .rank
            .as_ref()
            .and_then(rank_to_string)
            .map(|r| r.to_lowercase())
            .unwrap_or_else(|| "unknown".to_string());
        let resolved_kingdom = classification_by_rank.get("KINGDOM").cloned();

        TaxonResult {
            id: build_taxon_path(resolved_name, &resolved_rank, resolved_kingdom.as_deref()),
            taxon_id: usage
                .key
                .as_deref()
                .and_then(|k| k.parse::<u64>().ok())
                .map(gbif_taxon_uri),
            scientific_name: resolved_name.to_string(),
            common_name: None,
            photo_url: None,
            rank: resolved_rank,
            kingdom: resolved_kingdom,
            phylum: classification_by_rank.get("PHYLUM").cloned(),
            class: classification_by_rank.get("CLASS").cloned(),
            order: classification_by_rank.get("ORDER").cloned(),
            family: classification_by_rank.get("FAMILY").cloned(),
            genus: classification_by_rank.get("GENUS").cloned(),
            species: classification_by_rank.get("SPECIES").cloned(),
            source: "gbif".to_string(),
            conservation_status,
            matched_synonym: None,
        }
    }
}

impl Default for GbifClient {
    fn default() -> Self {
        Self::new()
    }
}

/// How well a taxon's names match a search query, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum NameMatch {
    /// A name is the query, ignoring case and spacing.
    Exact,
    /// A name contains the query.
    Partial,
    /// No name contains the query; GBIF matched something else, such as an
    /// author or a description.
    None,
}

impl NameMatch {
    pub(super) fn of<'a>(query: &str, names: impl IntoIterator<Item = &'a str>) -> Self {
        let query = normalize_name(query);
        names
            .into_iter()
            .map(|name| {
                let name = normalize_name(name);
                if name == query {
                    Self::Exact
                } else if name.contains(&query) {
                    Self::Partial
                } else {
                    Self::None
                }
            })
            .min()
            .unwrap_or(Self::None)
    }
}

fn normalize_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The scientific and common names of a search hit. The scientific name is
/// the canonical one, without authorship: an author isn't a name of the
/// taxon. Hybrids have no canonical name, but nor do they have authorship.
fn search_result_names(item: &NameUsageSearchResult) -> impl Iterator<Item = &str> {
    item.canonical_name
        .as_deref()
        .or(item.scientific_name.as_deref())
        .into_iter()
        .chain(
            item.vernacular_names
                .iter()
                .map(|v| v.vernacular_name.as_str()),
        )
}

/// The scientific and common names of a name usage, as for
/// [`search_result_names`].
fn name_usage_names(usage: &NameUsage) -> impl Iterator<Item = &str> {
    std::iter::once(
        usage
            .canonical_name
            .as_deref()
            .unwrap_or(usage.scientific_name.as_str()),
    )
    .chain(usage.vernacular_name.as_deref())
}

/// Ranks below species, as `TaxonResult::rank` spells them.
pub(super) fn is_infraspecific_rank(rank: &str) -> bool {
    matches!(
        rank,
        "subspecies"
            | "variety"
            | "subvariety"
            | "form"
            | "subform"
            | "infraspecific_name"
            | "infrasubspecific_name"
    )
}

/// Pick the best vernacular name for a search result.
fn pick_vernacular_name(item: &NameUsageSearchResult) -> Option<String> {
    pick_vernacular(&item.vernacular_names)
}

/// Pick the best vernacular name from a list of GBIF vernacular entries.
///
/// Preference order: English + `preferred`, then any English-tagged, then an
/// untagged entry (GBIF often omits the language tag for English), then any
/// `preferred` entry, then the first available. The English-and-preferred tier
/// comes first because GBIF's lists routinely include several conflicting
/// English names (e.g. *Acer saccharinum* lists "Red Maple" ahead of "Silver
/// Maple"); only the authoritative `preferred` flag disambiguates them.
///
/// Within a tier the name the most sources agree on wins (see
/// [`most_agreed_vernacular`]), because the first entry is often an oddity
/// (e.g. the banding code "BCNH" for *Nycticorax nycticorax*).
fn pick_vernacular(names: &[VernacularName]) -> Option<String> {
    // The serialized form of `VernacularNameLanguage::Eng` is "eng"; we
    // compare via a serde round-trip so we don't depend on the enum's
    // identifier munging. An untagged entry has no language in search
    // results and an empty one from `/species/{key}/vernacularNames`.
    fn language(v: &VernacularName) -> Option<String> {
        v.language
            .as_ref()
            .and_then(rank_to_string)
            .filter(|l| !l.is_empty())
    }
    fn is_preferred(v: &&VernacularName) -> bool {
        v.preferred == Some(true)
    }

    let english: Vec<&VernacularName> = names
        .iter()
        .filter(|v| language(v).as_deref() == Some("eng"))
        .collect();
    let preferred_english: Vec<&VernacularName> =
        english.iter().copied().filter(is_preferred).collect();
    let untagged: Vec<&VernacularName> = names.iter().filter(|v| language(v).is_none()).collect();
    let preferred: Vec<&VernacularName> = names.iter().filter(is_preferred).collect();

    // English + preferred. Each source sets the flag for itself, so a few
    // checklists often back one name each (*Canis lupus*: "Dog", "Grey
    // Wolf", "Wolf"); the rest of the English entries break that tie.
    most_agreed_vernacular(&preferred_english, &english)
        // English-tagged.
        .or_else(|| most_agreed_vernacular(&english, &[]))
        // Untagged (GBIF often omits the language tag for English).
        .or_else(|| most_agreed_vernacular(&untagged, &[]))
        // Preferred.
        .or_else(|| most_agreed_vernacular(&preferred, &[]))
        // First available.
        .or_else(|| names.first().map(|v| v.vernacular_name.clone()))
}

/// Entries for one vernacular name, ignoring case and punctuation.
struct VernacularTally<'a> {
    key: String,
    sources: HashSet<&'a str>,
    /// Search results don't say where an entry came from.
    unsourced: usize,
    /// (spelling, entries), in listed order.
    spellings: Vec<(&'a str, usize)>,
}

impl VernacularTally<'_> {
    /// One vote per source, however many times it lists the name. Entries
    /// with no source can't be told apart, so each one counts.
    fn votes(&self) -> usize {
        self.sources.len() + self.unsourced
    }
}

/// Group entries by name, in listed order. Entries that differ only in case
/// or punctuation ("Black-crowned Night Heron" / "Black-crowned Night-Heron")
/// are the same name.
fn tally_vernacular<'a>(entries: &[&'a VernacularName]) -> Vec<VernacularTally<'a>> {
    let mut tallies: Vec<VernacularTally<'a>> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for v in entries {
        let key: String = v
            .vernacular_name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        // Nothing but punctuation ("?", "-") isn't a name.
        if key.is_empty() {
            continue;
        }
        let i = *index.entry(key.clone()).or_insert_with(|| {
            tallies.push(VernacularTally {
                key,
                sources: HashSet::new(),
                unsourced: 0,
                spellings: Vec::new(),
            });
            tallies.len() - 1
        });
        let tally = &mut tallies[i];
        match v.source.as_deref() {
            Some(source) => {
                tally.sources.insert(source);
            }
            None => tally.unsourced += 1,
        }
        match tally
            .spellings
            .iter_mut()
            .find(|(s, _)| *s == v.vernacular_name)
        {
            Some((_, n)) => *n += 1,
            None => tally.spellings.push((&v.vernacular_name, 1)),
        }
    }
    tallies
}

/// The name in `tier` that the most sources agree on, in its most frequent
/// spelling, or `None` when `tier` has no usable name.
///
/// Names level on votes within `tier` are separated by their votes in
/// `tie_break`, and after that by which was listed first.
fn most_agreed_vernacular(
    tier: &[&VernacularName],
    tie_break: &[&VernacularName],
) -> Option<String> {
    let tie_break = tally_vernacular(tie_break);
    let tie_votes: HashMap<&str, usize> = tie_break
        .iter()
        .map(|t| (t.key.as_str(), t.votes()))
        .collect();

    let winner = first_max_by_key(tally_vernacular(tier), |t| {
        (
            t.votes(),
            tie_votes.get(t.key.as_str()).copied().unwrap_or(0),
        )
    })?;
    first_max_by_key(winner.spellings, |(_, n)| *n).map(|(s, _)| s.to_string())
}

/// `Iterator::max_by_key`, except that the first maximum wins, not the last.
fn first_max_by_key<T, K: Ord>(
    items: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> K,
) -> Option<T> {
    let mut best: Option<(K, T)> = None;
    for item in items {
        let k = key(&item);
        if best.as_ref().is_none_or(|(b, _)| k > *b) {
            best = Some((k, item));
        }
    }
    best.map(|(_, item)| item)
}

/// Cache hit/miss/entry-count snapshot.
#[allow(dead_code)] // exposed for future health/diagnostics endpoint
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CacheStats {
    pub entries: u64,
    pub hits: u64,
    pub misses: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Build a NameUsageSearchResult from a JSON literal. Uses the wire
    /// format so we don't have to construct each generated field by hand.
    fn make_search_result(
        canonical_name: &str,
        rank: &str,
        vernacular_name: Option<&str>,
        vernacular_names: Vec<serde_json::Value>,
    ) -> NameUsageSearchResult {
        let mut obj = serde_json::Map::new();
        obj.insert("canonicalName".into(), json!(canonical_name));
        obj.insert("scientificName".into(), json!(canonical_name));
        obj.insert("rank".into(), json!(rank));
        obj.insert("kingdom".into(), json!("Fungi"));
        obj.insert("vernacularNames".into(), json!(vernacular_names));
        // The generated `NameUsageSearchResult` has several non-Option Vec /
        // Map fields that lack `#[serde(default)]`, so the wire deserializer
        // requires them to be present even when empty.
        obj.insert("descriptions".into(), json!([]));
        obj.insert("habitats".into(), json!([]));
        obj.insert("nomenclaturalStatus".into(), json!([]));
        obj.insert("threatStatuses".into(), json!([]));
        obj.insert("higherClassificationMap".into(), json!({}));
        if let Some(v) = vernacular_name {
            // NameUsageSearchResult has no top-level vernacular_name field;
            // the old crate's `vernacularName` lived only on its hand-written
            // SearchResult. Inject it as the first untagged entry so the
            // "prefer top-level" test still meaningfully exercises the code
            // path that prefers an explicit appview-supplied name.
            let mut nv = serde_json::Map::new();
            nv.insert("vernacularName".into(), json!(v));
            // Tag as English so it sorts ahead of any locale-tagged
            // alternatives.
            nv.insert("language".into(), json!("eng"));
            let arr = obj
                .get_mut("vernacularNames")
                .and_then(|v| v.as_array_mut())
                .unwrap();
            arr.insert(0, serde_json::Value::Object(nv));
        }
        serde_json::from_value(serde_json::Value::Object(obj)).unwrap()
    }

    fn vn(name: &str, language: Option<&str>, preferred: Option<bool>) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert("vernacularName".into(), json!(name));
        if let Some(l) = language {
            m.insert("language".into(), json!(l));
        }
        if let Some(p) = preferred {
            m.insert("preferred".into(), json!(p));
        }
        serde_json::Value::Object(m)
    }

    #[test]
    fn test_vernacular_prefers_top_level_field() {
        let client = GbifClient::new();
        let item = make_search_result(
            "Quercus alba",
            "SPECIES",
            Some("White Oak"),
            vec![vn("Chêne blanc", Some("fra"), None)],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("White Oak"));
    }

    #[test]
    fn test_vernacular_prefers_english_tagged() {
        let client = GbifClient::new();
        let item = make_search_result(
            "Quercus alba",
            "SPECIES",
            None,
            vec![
                vn("Chêne blanc", Some("fra"), None),
                vn("White Oak", Some("eng"), None),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("White Oak"));
    }

    #[test]
    fn test_vernacular_untagged_fallback() {
        // Reproduces the Erysiphaceae / "Powdery Mildews" case:
        // GBIF returns the English name with no language tag.
        let client = GbifClient::new();
        let item = make_search_result(
            "Erysiphaceae",
            "FAMILY",
            None,
            vec![
                vn("Meldugfamilien", Some("dan"), None),
                vn("Powdery Mildews", None, None),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("Powdery Mildews"));
    }

    #[test]
    fn test_vernacular_preferred_fallback() {
        let client = GbifClient::new();
        let item = make_search_result(
            "Passer domesticus",
            "SPECIES",
            None,
            vec![
                vn("Gorrión común", Some("spa"), Some(true)),
                vn("Moineau domestique", Some("fra"), None),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("Gorrión común"));
    }

    #[test]
    fn test_vernacular_first_available_fallback() {
        let client = GbifClient::new();
        let item = make_search_result(
            "Passer domesticus",
            "SPECIES",
            None,
            vec![
                vn("Gorrión común", Some("spa"), None),
                vn("Moineau domestique", Some("fra"), None),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("Gorrión común"));
    }

    #[test]
    fn test_vernacular_none_when_empty() {
        let client = GbifClient::new();
        let item = make_search_result("Erysiphaceae", "FAMILY", None, vec![]);
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name, None);
    }

    #[test]
    fn test_vernacular_english_beats_untagged() {
        let client = GbifClient::new();
        let item = make_search_result(
            "Erysiphaceae",
            "FAMILY",
            None,
            vec![
                vn("Powdery Mildews", None, None),
                vn("Powdery Mildew Fungi", Some("eng"), None),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("Powdery Mildew Fungi"));
    }

    #[test]
    fn test_vernacular_preferred_english_beats_earlier_english() {
        // Reproduces the Acer saccharinum case: GBIF lists a non-preferred
        // "Red Maple" ahead of the authoritative `preferred` "Silver Maple".
        // The preferred English entry must win despite appearing later.
        let client = GbifClient::new();
        let item = make_search_result(
            "Acer saccharinum",
            "SPECIES",
            None,
            vec![
                vn("Red Maple", Some("eng"), None),
                vn("Silver Maple", Some("eng"), Some(true)),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(result.common_name.as_deref(), Some("Silver Maple"));
    }

    #[test]
    fn test_vernacular_majority_breaks_tie_among_english() {
        // Reproduces the Nycticorax nycticorax case (#873): GBIF sorts the
        // banding code "BCNH" ahead of the name most sources agree on.
        let client = GbifClient::new();
        let item = make_search_result(
            "Nycticorax nycticorax",
            "SPECIES",
            None,
            vec![
                vn("BCNH", Some("eng"), None),
                vn("Black-crowned Night Heron", Some("eng"), None),
                vn("Black-crowned Night-Heron", Some("eng"), None),
                vn("Black-crowned Night Heron", Some("eng"), None),
            ],
        );
        let result = client.search_result_to_taxon(&item);
        assert_eq!(
            result.common_name.as_deref(),
            Some("Black-crowned Night Heron")
        );
    }

    // ---------- `/species/{key}/vernacularNames` shape ----------
    //
    // Unlike search results, these entries carry `source` and `preferred`,
    // and an untagged entry has `"language": ""` rather than no language key.

    fn detail_vn(
        name: &str,
        language: &str,
        preferred: Option<bool>,
        source: &str,
    ) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert("vernacularName".into(), json!(name));
        m.insert("language".into(), json!(language));
        m.insert("source".into(), json!(source));
        if let Some(p) = preferred {
            m.insert("preferred".into(), json!(p));
        }
        serde_json::Value::Object(m)
    }

    fn pick_detail(names: Vec<serde_json::Value>) -> Option<String> {
        let names: Vec<gbif::checklistbank::types::VernacularName> =
            serde_json::from_value(json!(names)).unwrap();
        pick_vernacular(&names)
    }

    #[test]
    fn test_vernacular_most_sources_wins_among_preferred_english() {
        // Reproduces the Nycticorax nycticorax case.
        let pick = pick_detail(vec![
            detail_vn("Night-heron", "eng", Some(true), "UKSI"),
            detail_vn("Black-crowned Night Heron", "eng", Some(true), "IUCN"),
            detail_vn("Black-crowned Night Heron", "eng", Some(true), "Dyntaxa"),
        ]);
        assert_eq!(pick.as_deref(), Some("Black-crowned Night Heron"));
    }

    #[test]
    fn test_vernacular_preferred_english_beats_english_majority() {
        // More sources say "Scotch broom", but the `preferred` flag still
        // outranks a plain majority.
        let pick = pick_detail(vec![
            detail_vn("Scotch broom", "eng", None, "ITIS"),
            detail_vn("Scotch broom", "eng", None, "TAXREF"),
            detail_vn("Scotch broom", "eng", None, "Catalogue of Life"),
            detail_vn("Broom", "eng", Some(true), "UKSI"),
        ]);
        assert_eq!(pick.as_deref(), Some("Broom"));
    }

    #[test]
    fn test_vernacular_full_tie_keeps_first_listed() {
        // Reproduces the Umbellularia californica case: two preferred English
        // names from one source each, and nothing else to separate them.
        let pick = pick_detail(vec![
            detail_vn("California Bay", "eng", Some(true), "IUCN"),
            detail_vn("Californian Bay", "eng", Some(true), "UKSI"),
        ]);
        assert_eq!(pick.as_deref(), Some("California Bay"));
    }

    #[test]
    fn test_vernacular_preferred_tie_broken_by_all_english() {
        // Reproduces the Canis lupus case: three preferred English names from
        // one source each, with "Dog" listed first. The unflagged English
        // entries settle it.
        let pick = pick_detail(vec![
            detail_vn("Dog", "eng", Some(true), "Dutch Caribbean Species Register"),
            detail_vn("Grey Wolf", "eng", Some(true), "IUCN"),
            detail_vn("Wolf", "eng", Some(true), "UKSI"),
            detail_vn("Wolf", "eng", None, "ITIS"),
            detail_vn("Wolf", "eng", None, "Catalogue of Life"),
        ]);
        assert_eq!(pick.as_deref(), Some("Wolf"));
    }

    #[test]
    fn test_vernacular_repeats_from_one_source_count_once() {
        // Reproduces the Umbellularia californica case: Catalogue of Life
        // lists "Oregon-myrtle" twice, which must not outvote a name two
        // independent sources agree on.
        let pick = pick_detail(vec![
            detail_vn("Oregon-myrtle", "eng", None, "Catalogue of Life"),
            detail_vn("Oregon-myrtle", "eng", None, "Catalogue of Life"),
            detail_vn("California Bay", "eng", None, "ITIS"),
            detail_vn("California Bay", "eng", None, "TAXREF"),
        ]);
        assert_eq!(pick.as_deref(), Some("California Bay"));
    }

    #[test]
    fn test_vernacular_empty_language_is_untagged() {
        let pick = pick_detail(vec![
            detail_vn("Meldugfamilien", "dan", None, "Dyntaxa"),
            detail_vn("Powdery Mildews", "", None, "Catalogue of Life"),
        ]);
        assert_eq!(pick.as_deref(), Some("Powdery Mildews"));
    }

    #[test]
    fn test_vernacular_names_without_letters_or_digits_do_not_vote() {
        let pick = pick_detail(vec![
            detail_vn("?", "eng", None, "ITIS"),
            detail_vn("-", "eng", None, "TAXREF"),
            detail_vn("Coast Live Oak", "eng", None, "Catalogue of Life"),
        ]);
        assert_eq!(pick.as_deref(), Some("Coast Live Oak"));
    }

    #[test]
    fn test_iucn_category_from_str() {
        assert_eq!("EX".parse::<IucnCategory>(), Ok(IucnCategory::Ex));
        assert_eq!("LC".parse::<IucnCategory>(), Ok(IucnCategory::Lc));
        assert!("XX".parse::<IucnCategory>().is_err());
        assert!("ex".parse::<IucnCategory>().is_err());
    }

    #[test]
    fn test_gbif_taxon_uri_format() {
        // The shape the ingester parses back out (`observing-db::processing`).
        assert_eq!(
            gbif_taxon_uri(5231190),
            "https://www.gbif.org/species/5231190"
        );
    }

    #[test]
    fn test_search_result_carries_gbif_taxon_id() {
        let client = GbifClient::new();
        let mut item = make_search_result("Passer domesticus", "SPECIES", None, vec![]);
        item.key = Some(5231190);
        let result = client.search_result_to_taxon(&item);
        assert_eq!(
            result.taxon_id.as_deref(),
            Some("https://www.gbif.org/species/5231190"),
            "a backbone key must surface as a stable dwc:taxonID URI"
        );
    }

    #[test]
    fn test_search_result_taxon_id_none_without_key() {
        let client = GbifClient::new();
        // `make_search_result` leaves `key` unset (None).
        let item = make_search_result("Passer domesticus", "SPECIES", None, vec![]);
        let result = client.search_result_to_taxon(&item);
        assert!(
            result.taxon_id.is_none(),
            "no backbone key means no taxonID, got {:?}",
            result.taxon_id
        );
    }

    // ---------- match_name_raw cache regression tests (#269) ----------
    //
    // These cover the fix that wraps `/v2/species/match` results in the
    // moka cache so concurrent / repeated lookups for the same name don't
    // each hit GBIF and risk getting inconsistent responses (the bug that
    // produced the "Taxon not found" flash). Tests spin up a wiremock
    // server, point a `GbifClient` at it, and assert the upstream is hit
    // exactly the expected number of times.

    use wiremock::matchers::{method, path, path_regex, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Minimal NameUsageMatch JSON the wire deserializer will accept,
    /// with a real usage so the resolver doesn't drop it as "empty".
    fn match_response_body(name: &str, key: &str) -> serde_json::Value {
        json!({
            "synonym": false,
            "usage": {
                "key": key,
                "name": name,
                "canonicalName": name,
                "rank": "SPECIES"
            },
            "classification": []
        })
    }

    #[tokio::test]
    async fn match_name_raw_caches_repeated_lookups() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .and(query_param("scientificName", "Quercus alba"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(match_response_body("Quercus alba", "1")),
            )
            // The whole point: even two back-to-back identical lookups must
            // hit GBIF exactly once.
            .expect(1)
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());

        let r1 = client
            .match_name_raw("Quercus alba", Some("Plantae"))
            .await
            .expect("first lookup succeeds");
        let r2 = client
            .match_name_raw("Quercus alba", Some("Plantae"))
            .await
            .expect("second lookup succeeds");

        let usage1 = r1.expect("first call returns Some").usage.expect("usage");
        let usage2 = r2.expect("second call returns Some").usage.expect("usage");
        assert_eq!(usage1.key.as_deref(), Some("1"));
        assert_eq!(usage2.key.as_deref(), Some("1"));
        // server.verify() on drop will panic if expect(1) was violated.
    }

    #[tokio::test]
    async fn match_name_raw_caches_misses_as_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .respond_with(ResponseTemplate::new(404))
            // A second lookup for a name GBIF said didn't exist must also
            // be served from cache, not re-queried.
            .expect(1)
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());

        assert!(client
            .match_name_raw("Doesnotexistus invalidus", None)
            .await
            .expect("lookup completes")
            .is_none());
        assert!(client
            .match_name_raw("Doesnotexistus invalidus", None)
            .await
            .expect("lookup completes")
            .is_none());
    }

    #[tokio::test]
    async fn match_name_raw_keys_by_kingdom_hint() {
        // Different kingdom hints must NOT collide in the cache — they
        // can produce different matches in GBIF (the disambiguation
        // whole reason for the hint), so each (name, kingdom) pair gets
        // its own upstream call.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .and(query_param("kingdom", "Plantae"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(match_response_body("Morus", "100")),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .and(query_param("kingdom", "Animalia"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(match_response_body("Morus", "200")),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());

        let plant = client
            .match_name_raw("Morus", Some("Plantae"))
            .await
            .unwrap()
            .unwrap();
        let bird = client
            .match_name_raw("Morus", Some("Animalia"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(plant.usage.unwrap().key.as_deref(), Some("100"));
        assert_eq!(bird.usage.unwrap().key.as_deref(), Some("200"));

        // And the cache really is keyed on (name, kingdom): a repeat of
        // either lookup is served from cache, not the upstream.
        let _ = client
            .match_name_raw("Morus", Some("Plantae"))
            .await
            .unwrap();
        let _ = client
            .match_name_raw("Morus", Some("Animalia"))
            .await
            .unwrap();
    }

    /// Mount a recorded `verbose=true` match for `name`, answering the plain
    /// request with the same response minus its alternatives, as GBIF does.
    async fn mount_homonym_match(server: &MockServer, name: &str, verbose_json: &str) {
        let verbose: serde_json::Value = serde_json::from_str(verbose_json).unwrap();
        let mut plain = verbose.clone();
        plain["diagnostics"]
            .as_object_mut()
            .unwrap()
            .remove("alternatives");
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .and(query_param("scientificName", name))
            .and(query_param_is_missing("verbose"))
            .respond_with(ResponseTemplate::new(200).set_body_json(plain))
            .expect(1)
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .and(query_param("scientificName", name))
            .and(query_param("verbose", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(verbose))
            .expect(1)
            .mount(server)
            .await;
    }

    /// A children page asks GBIF for that window and reports whether GBIF
    /// has more past it (#712: the tree used to stop at the first 20).
    #[tokio::test]
    async fn children_pages_through_gbif() {
        let server = MockServer::start().await;
        for (offset, names, end) in [
            (0, ["Acer barbatum", "Acer binzayedii"], false),
            (2, ["Acer campestre", "Acer rubrum"], true),
        ] {
            let results: Vec<_> = names
                .iter()
                .map(|n| {
                    json!({
                        "key": 1,
                        "datasetKey": "d7dddbf4-2cf0-4f39-9b2a-bb099caae36c",
                        "origin": "SOURCE",
                        "issues": [],
                        "scientificName": n,
                        "rank": "SPECIES",
                    })
                })
                .collect();
            Mock::given(method("GET"))
                .and(path("/v1/species/3189834/children"))
                .and(query_param("offset", offset.to_string()))
                .and(query_param("limit", "2"))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    json!({ "offset": offset, "limit": 2, "endOfRecords": end, "results": results }),
                ))
                .expect(1)
                .mount(&server)
                .await;
        }

        let client = GbifClient::with_base_url(&server.uri());
        let first = client.get_children("gbif:3189834", 0, 2).await.unwrap();
        let second = client.get_children("gbif:3189834", 2, 2).await.unwrap();
        let names = |p: &ChildrenPage| {
            p.children
                .iter()
                .map(|c| c.scientific_name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&first), ["Acer barbatum", "Acer binzayedii"]);
        assert!(first.has_more);
        assert_eq!(names(&second), ["Acer campestre", "Acer rubrum"]);
        assert!(!second.has_more);
    }

    /// GBIF answers "Sciurus" in Animalia with Chordata, since the name has
    /// two usages. Only one is accepted, so the lookup goes by its key, and
    /// a repeat is served from the cache.
    #[tokio::test]
    async fn a_homonym_with_one_accepted_reading_is_looked_up_by_its_key() {
        let server = MockServer::start().await;
        mount_homonym_match(
            &server,
            "Sciurus",
            include_str!("../../../observing-taxonomy-gbif/fixtures/sciurus_animalia.json"),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/v1/species/2437489/children"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
            .expect(1)
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());
        for _ in 0..2 {
            client
                .get_children_by_name("Sciurus", Some("Animalia"), 0, 20)
                .await
                .expect("lookup succeeds");
        }
        // server.verify() on drop checks each upstream was hit exactly once.
    }

    /// "Anisoptera" in Animalia has four provisional genera and no accepted
    /// one, so there is nothing to look up.
    #[tokio::test]
    async fn a_homonym_with_no_accepted_reading_is_not_found() {
        let server = MockServer::start().await;
        mount_homonym_match(
            &server,
            "Anisoptera",
            include_str!("../../../observing-taxonomy-gbif/fixtures/anisoptera_animalia.json"),
        )
        .await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/v1/species/\d+/children$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [] })))
            .expect(0)
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());
        let children = client
            .get_children_by_name("Anisoptera", Some("Animalia"), 0, 20)
            .await
            .expect("lookup succeeds");
        assert!(children.children.is_empty());
        assert!(!children.has_more);
    }

    /// End-to-end through the public `validate` path: an EXACT GBIF match
    /// resolves a taxon whose `taxon_id` is the GBIF species URI. This is the
    /// value the occurrence write path reads back as the identification's
    /// `taxonID` when the user didn't supply one from autocomplete.
    #[tokio::test]
    async fn validate_exact_match_carries_gbif_taxon_id() {
        let server = MockServer::start().await;
        // Diagnostics needs its non-nullable collection fields present, the
        // same way `make_search_result` fills empty required arrays/maps.
        let body = json!({
            "synonym": false,
            "usage": {
                "key": "5231190",
                "name": "Passer domesticus",
                "canonicalName": "Passer domesticus",
                "rank": "SPECIES"
            },
            "classification": [],
            "diagnostics": {
                "matchType": "EXACT",
                "issues": [],
                "processingFlags": [],
                "alternatives": [],
                "timings": {}
            }
        });
        Mock::given(method("GET"))
            .and(path("/v2/species/match"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());
        let resp = client.validate("Passer domesticus", None).await;

        assert!(resp.valid, "an EXACT match should validate");
        let taxon = resp.taxon.expect("an exact match returns a taxon");
        assert_eq!(
            taxon.taxon_id.as_deref(),
            Some("https://www.gbif.org/species/5231190"),
            "the resolved taxon carries the GBIF species URI used as dwc:taxonID"
        );
    }

    /// One request at GBIF's maximum page size, and no more: the entries that
    /// decide the pick can sit past the first 100 (*Achillea millefolium*
    /// only reaches "Yarrow" that way), but following pages without bound
    /// isn't worth it for a taxon with thousands of names.
    #[tokio::test]
    async fn get_name_usage_vernacular_names_fetches_one_max_size_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/species/2480863/vernacularNames"))
            .and(query_param("limit", "1000"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "endOfRecords": false,
                "results": [
                    vn("BCNH", Some("eng"), None),
                    vn("Black-crowned Night Heron", Some("eng"), Some(true)),
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());
        let names = client
            .get_name_usage_vernacular_names(2480863)
            .await
            .expect("lookup succeeds");

        assert_eq!(names.len(), 2);
        // server.verify() on drop will panic if expect(1) was violated.
    }

    #[tokio::test]
    async fn get_name_usage_vernacular_names_empty_on_404() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/species/1/vernacularNames"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());
        let names = client
            .get_name_usage_vernacular_names(1)
            .await
            .expect("a 404 is not an error");

        assert!(names.is_empty());
    }

    // ---------- synonyms in search results (#1026) ----------

    /// One backbone search hit in the wire format. `accepted_key` makes it a
    /// synonym of that usage.
    fn search_hit(
        key: i32,
        name: &str,
        rank: &str,
        accepted_key: Option<i32>,
    ) -> serde_json::Value {
        json!({
            "key": key,
            "canonicalName": name,
            "scientificName": name,
            "rank": rank,
            "kingdom": "Animalia",
            "synonym": accepted_key.is_some(),
            "taxonomicStatus": if accepted_key.is_some() { "SYNONYM" } else { "ACCEPTED" },
            "acceptedKey": accepted_key,
            "descriptions": [],
            "habitats": [],
            "nomenclaturalStatus": [],
            "threatStatuses": [],
            "vernacularNames": [],
            "higherClassificationMap": {}
        })
    }

    async fn mount_search(server: &MockServer, hits: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path("/v1/species/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "offset": 0,
                "limit": 10,
                "endOfRecords": true,
                "results": hits
            })))
            .mount(server)
            .await;
    }

    /// `/v1/species/2480873` as GBIF returns it, trimmed.
    async fn mount_snowy_egret_usage(server: &MockServer, expected_calls: u64) {
        Mock::given(method("GET"))
            .and(path("/v1/species/2480873"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "key": 2480873,
                "datasetKey": "d7dddbf4-2cf0-4f39-9b2a-bb099caae36c",
                "kingdom": "Animalia",
                "phylum": "Chordata",
                "class": "Aves",
                "order": "Pelecaniformes",
                "family": "Ardeidae",
                "genus": "Egretta",
                "species": "Egretta thula",
                "scientificName": "Egretta thula (Molina, 1782)",
                "canonicalName": "Egretta thula",
                "vernacularName": "Snowy Egret",
                "rank": "SPECIES",
                "origin": "SOURCE",
                "taxonomicStatus": "ACCEPTED",
                "nomenclaturalStatus": [],
                "issues": []
            })))
            .expect(expected_calls)
            .mount(server)
            .await;
    }

    fn names(results: &[(TaxonResult, Option<u64>)]) -> Vec<&str> {
        results
            .iter()
            .map(|(t, _)| t.scientific_name.as_str())
            .collect()
    }

    /// GBIF's actual order for "snowy egret": the accepted species comes after
    /// two of its synonyms. The synonyms add nothing, so they go, and GBIF is
    /// not asked about a taxon the results already hold.
    #[tokio::test]
    async fn search_drops_synonyms_of_an_accepted_taxon_in_the_results() {
        let server = MockServer::start().await;
        mount_search(
            &server,
            vec![
                search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873)),
                search_hit(7190966, "Egretta thula thula", "SUBSPECIES", None),
                search_hit(9693910, "Leucophoyx thula", "SPECIES", Some(2480873)),
                search_hit(2480873, "Egretta thula", "SPECIES", None),
            ],
        )
        .await;
        mount_snowy_egret_usage(&server, 0).await;

        let client = GbifClient::with_base_url(&server.uri());
        let results = client
            .search_backbone_taxa("snowy egret", 10)
            .await
            .expect("search succeeds");

        // Ranking then puts the species ahead of its subspecies.
        assert_eq!(
            names(&results),
            vec!["Egretta thula", "Egretta thula thula"]
        );
    }

    /// A synonym whose accepted taxon isn't in the results stands in for it,
    /// in the synonym's place.
    #[tokio::test]
    async fn search_replaces_a_synonym_with_its_missing_accepted_taxon() {
        let server = MockServer::start().await;
        mount_search(
            &server,
            vec![
                search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873)),
                search_hit(7190966, "Egretta thula thula", "SUBSPECIES", None),
            ],
        )
        .await;
        mount_snowy_egret_usage(&server, 1).await;

        let client = GbifClient::with_base_url(&server.uri());
        let results = client
            .search_backbone_taxa("ardea thula", 10)
            .await
            .expect("search succeeds");

        assert_eq!(
            names(&results),
            vec!["Egretta thula", "Egretta thula thula"]
        );
        let (accepted, key) = &results[0];
        assert_eq!(*key, Some(2480873));
        assert_eq!(
            accepted.taxon_id.as_deref(),
            Some(gbif_taxon_uri(2480873).as_str())
        );
        assert_eq!(accepted.common_name.as_deref(), Some("Snowy Egret"));
        assert_eq!(accepted.rank, "species");
    }

    /// Two synonyms of the same missing taxon: replacing both would list it
    /// twice, so only the first is replaced and the second dropped.
    #[tokio::test]
    async fn search_replaces_only_the_first_of_several_synonyms_of_one_taxon() {
        let server = MockServer::start().await;
        mount_search(
            &server,
            vec![
                search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873)),
                search_hit(7190966, "Egretta thula thula", "SUBSPECIES", None),
                search_hit(9693910, "Leucophoyx thula", "SPECIES", Some(2480873)),
            ],
        )
        .await;
        mount_snowy_egret_usage(&server, 1).await;

        let client = GbifClient::with_base_url(&server.uri());
        let results = client
            .search_backbone_taxa("thula", 10)
            .await
            .expect("search succeeds");

        assert_eq!(
            names(&results),
            vec!["Egretta thula", "Egretta thula thula"]
        );
    }

    /// If GBIF can't produce the accepted taxon, showing the synonym beats
    /// showing nothing.
    #[tokio::test]
    async fn search_keeps_a_synonym_whose_accepted_taxon_cannot_be_fetched() {
        let server = MockServer::start().await;
        mount_search(
            &server,
            vec![search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873))],
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/v1/species/2480873"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let client = GbifClient::with_base_url(&server.uri());
        let results = client
            .search_backbone_taxa("ardea thula", 10)
            .await
            .expect("search succeeds");

        assert_eq!(names(&results), vec!["Ardea thula"]);
    }

    // ---------- naming the synonym that matched ----------

    fn matched_synonyms(results: &[(TaxonResult, Option<u64>)]) -> Vec<Option<&str>> {
        results
            .iter()
            .map(|(t, _)| t.matched_synonym.as_deref())
            .collect()
    }

    /// A search for a synonym's name lists the accepted taxon, which would
    /// look like a miss without the synonym to say why it's there.
    #[tokio::test]
    async fn search_names_the_synonym_an_accepted_taxon_replaced() {
        let server = MockServer::start().await;
        mount_search(
            &server,
            vec![search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873))],
        )
        .await;
        mount_snowy_egret_usage(&server, 1).await;

        let client = GbifClient::with_base_url(&server.uri());
        let results = client
            .search_backbone_taxa("ardea thula", 10)
            .await
            .expect("search succeeds");

        assert_eq!(names(&results), vec!["Egretta thula"]);
        assert_eq!(matched_synonyms(&results), vec![Some("Ardea thula")]);
    }

    /// The same goes for a synonym dropped because its accepted taxon is
    /// already in the results.
    #[tokio::test]
    async fn search_names_a_dropped_synonym_that_matched() {
        let results = search_with_synonyms(
            vec![
                search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873)),
                search_hit(2480873, "Egretta thula", "SPECIES", None),
            ],
            "ardea",
        )
        .await;

        assert_eq!(matched_synonyms(&results), vec![Some("Ardea thula")]);
    }

    /// Of several matching synonyms, the one that matches best is named.
    #[tokio::test]
    async fn search_names_the_best_matching_synonym() {
        let results = search_with_synonyms(
            vec![
                search_hit(9693910, "Leucophoyx thula", "SPECIES", Some(2480873)),
                search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873)),
                search_hit(2480873, "Egretta thula", "SPECIES", None),
            ],
            "ardea thula",
        )
        .await;

        assert_eq!(matched_synonyms(&results), vec![Some("Ardea thula")]);
    }

    /// A taxon that matches the query as well by its own names needs no
    /// synonym to explain it.
    #[tokio::test]
    async fn search_names_no_synonym_when_the_taxon_matches_as_well() {
        let results = search_with_synonyms(
            vec![
                search_hit(4352342, "Ardea thula", "SPECIES", Some(2480873)),
                search_hit(2480873, "Egretta thula", "SPECIES", None),
            ],
            "thula",
        )
        .await;

        assert_eq!(matched_synonyms(&results), vec![None]);
    }

    async fn search_with_synonyms(
        hits: Vec<serde_json::Value>,
        query: &str,
    ) -> Vec<(TaxonResult, Option<u64>)> {
        let server = MockServer::start().await;
        mount_search(&server, hits).await;
        GbifClient::with_base_url(&server.uri())
            .search_backbone_taxa(query, 10)
            .await
            .expect("search succeeds")
    }

    // ---------- ranking search results (#1026) ----------

    /// `hit` with these vernacular names, untagged.
    fn with_vernacular(mut hit: serde_json::Value, names: &[&str]) -> serde_json::Value {
        hit["vernacularNames"] = names
            .iter()
            .map(|n| json!({ "vernacularName": n }))
            .collect();
        hit
    }

    /// `/v1/species/{key}` for a minimal accepted species.
    async fn mount_usage(server: &MockServer, key: i32, name: &str, vernacular: &str) {
        Mock::given(method("GET"))
            .and(path(format!("/v1/species/{key}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "key": key,
                "datasetKey": "d7dddbf4-2cf0-4f39-9b2a-bb099caae36c",
                "kingdom": "Animalia",
                "scientificName": name,
                "canonicalName": name,
                "vernacularName": vernacular,
                "rank": "SPECIES",
                "origin": "SOURCE",
                "taxonomicStatus": "ACCEPTED",
                "nomenclaturalStatus": [],
                "issues": []
            })))
            .mount(server)
            .await;
    }

    async fn search_with(hits: Vec<serde_json::Value>, query: &str) -> Vec<String> {
        let server = MockServer::start().await;
        mount_search(&server, hits).await;
        search_on(&server, query).await
    }

    async fn search_on(server: &MockServer, query: &str) -> Vec<String> {
        let client = GbifClient::with_base_url(&server.uri());
        let results = client
            .search_backbone_taxa(query, 10)
            .await
            .expect("search succeeds");
        names(&results).into_iter().map(String::from).collect()
    }

    /// A species named exactly by its common name comes before its
    /// subspecies, which GBIF lists first.
    #[tokio::test]
    async fn search_puts_a_species_before_its_subspecies() {
        let results = search_with(
            vec![
                with_vernacular(
                    search_hit(7190966, "Egretta thula thula", "SUBSPECIES", None),
                    &["Snowy Egret"],
                ),
                with_vernacular(
                    search_hit(6178109, "Egretta thula brewsteri", "SUBSPECIES", None),
                    &["Snowy Egret"],
                ),
                with_vernacular(
                    search_hit(2480873, "Egretta thula", "SPECIES", None),
                    &["Snowy Egret"],
                ),
            ],
            "snowy egret",
        )
        .await;

        assert_eq!(
            results,
            [
                "Egretta thula",
                "Egretta thula thula",
                "Egretta thula brewsteri"
            ]
        );
    }

    /// A query that names a subspecies gets the subspecies first.
    #[tokio::test]
    async fn search_puts_a_subspecies_first_when_the_query_names_it() {
        let results = search_with(
            vec![
                search_hit(5219243, "Vulpes vulpes", "SPECIES", None),
                search_hit(7193880, "Vulpes vulpes vulpes", "SUBSPECIES", None),
            ],
            "Vulpes vulpes vulpes",
        )
        .await;

        assert_eq!(results, ["Vulpes vulpes vulpes", "Vulpes vulpes"]);
    }

    /// GBIF's first hits for "mallard", trimmed. The species only arrives as
    /// the accepted taxon of a synonym, and the top hit is a snail whose only
    /// tie to the query is its author, Mallard. Names that match the query
    /// come first, an exact match before a partial one, and a replaced
    /// synonym's names still count for the taxon standing in for it.
    #[tokio::test]
    async fn search_ranks_mallard_first_for_mallard() {
        let server = MockServer::start().await;
        let mut snail = search_hit(
            7915485,
            "Leucozonia trinidadensis",
            "SPECIES",
            Some(2303996),
        );
        // The author is in the scientific name, but isn't a name of the taxon.
        snail["scientificName"] = json!("Leucozonia trinidadensis Mallard & Robin, 2005");
        mount_search(
            &server,
            vec![
                snail,
                with_vernacular(
                    search_hit(9442667, "Anas platyrhynchos platyrhynchos", "FORM", None),
                    &["Mallard (Northern)"],
                ),
                with_vernacular(
                    search_hit(10665544, "Anas oustaleti", "SPECIES", Some(9761484)),
                    &["Mariana Mallard"],
                ),
                with_vernacular(
                    search_hit(
                        6178366,
                        "Anas platyrhynchos diazi",
                        "SUBSPECIES",
                        Some(2498136),
                    ),
                    &["Mallard (Mexican)"],
                ),
                with_vernacular(
                    search_hit(
                        7191113,
                        "Anas platyrhynchos platyrhynchos",
                        "SUBSPECIES",
                        None,
                    ),
                    &["Common Mallard"],
                ),
                with_vernacular(
                    search_hit(
                        10853972,
                        "Mareca strepera x Anas platyrhynchos",
                        "SPECIES",
                        None,
                    ),
                    &["Gadwall x Mallard"],
                ),
            ],
        )
        .await;
        mount_usage(&server, 2303996, "Leucozonia nassa", "chestnut latirus").await;
        mount_usage(&server, 9761484, "Anas platyrhynchos", "Mallard").await;
        mount_usage(&server, 2498136, "Anas diazi", "Mexican Duck").await;

        let results = search_on(&server, "mallard").await;

        assert_eq!(
            results,
            [
                "Anas platyrhynchos",
                "Anas diazi",
                "Mareca strepera x Anas platyrhynchos",
                "Anas platyrhynchos platyrhynchos",
                "Anas platyrhynchos platyrhynchos",
                "Leucozonia nassa",
            ]
        );
    }

    /// A dropped synonym's names count for its accepted taxon, so searching
    /// an old name still puts the taxon it now goes by first.
    #[tokio::test]
    async fn search_ranks_a_taxon_by_the_names_of_its_dropped_synonyms() {
        let results = search_with(
            vec![
                search_hit(9693910, "Leucophoyx thula", "SPECIES", Some(2480873)),
                search_hit(2480879, "Egretta tricolor", "SPECIES", None),
                search_hit(2480873, "Egretta thula", "SPECIES", None),
            ],
            "Leucophoyx thula",
        )
        .await;

        assert_eq!(results, ["Egretta thula", "Egretta tricolor"]);
    }
}
